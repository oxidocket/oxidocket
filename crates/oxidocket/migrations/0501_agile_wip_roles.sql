-- Agile, round 2:
-- * WIP limits are soft (a warning) unless a column opts into 'hard'
--   enforcement, which every status change respects.
-- * Who may start and complete sprints is configurable per board.
-- * Boards carry a version for optimistic concurrency (If-Match).

ALTER TABLE board_columns
    ADD COLUMN wip_enforce text NOT NULL DEFAULT 'soft' CHECK (wip_enforce IN ('soft', 'hard'));

ALTER TABLE boards
    ADD COLUMN sprint_manager_role text NOT NULL DEFAULT 'member'
        CHECK (sprint_manager_role IN ('member', 'admin')),
    ADD COLUMN version int NOT NULL DEFAULT 1;

-- Hard WIP checks look up the columns that show a status.
CREATE INDEX board_column_statuses_project_status_idx
    ON board_column_statuses (project_id, status_id);
