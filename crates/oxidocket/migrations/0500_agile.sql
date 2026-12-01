-- Agile: boards (columns, WIP limits, scope filter, swimlanes, per-board
-- ranks) and sprints. Owned by the agile team (0500-0599).

CREATE TABLE boards (
    id              uuid PRIMARY KEY,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name            text NOT NULL,
    kind            text NOT NULL CHECK (kind IN ('kanban', 'scrum')),
    -- Structured scope filter (see agile::filter::BoardFilter), or NULL for
    -- every issue of the project.
    filter          jsonb,
    -- An OQL scope, evaluated through agile::filter::OqlEvaluator when the
    -- search feature registers one.
    filter_oql      text,
    swimlanes       text NOT NULL DEFAULT 'none'
                    CHECK (swimlanes IN ('none', 'assignee', 'parent', 'priority', 'type')),
    -- 'project': cards follow the issues' project rank; 'board': board_ranks.
    ordering        text NOT NULL DEFAULT 'project' CHECK (ordering IN ('project', 'board')),
    allow_parallel_sprints boolean NOT NULL DEFAULT false,
    -- Kanban: hide issues resolved (done category) more than N days ago.
    hide_done_after_days int CHECK (hide_done_after_days BETWEEN 0 AND 3650),
    sprint_seq      int NOT NULL DEFAULT 0,
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, id)
);
CREATE INDEX boards_project_idx ON boards (project_id, created_at, id);

CREATE TABLE board_columns (
    id              uuid PRIMARY KEY,
    board_id        uuid NOT NULL REFERENCES boards (id) ON DELETE CASCADE,
    name            text NOT NULL,
    position        int NOT NULL,
    min_wip         int CHECK (min_wip >= 0),
    max_wip         int CHECK (max_wip >= 1),
    CHECK (min_wip IS NULL OR max_wip IS NULL OR min_wip <= max_wip),
    UNIQUE (board_id, id),
    UNIQUE (board_id, position) DEFERRABLE INITIALLY DEFERRED
);

-- A status shows in at most one column of a board; unmapped statuses are hidden.
CREATE TABLE board_column_statuses (
    board_id        uuid NOT NULL,
    column_id       uuid NOT NULL,
    project_id      uuid NOT NULL,
    status_id       uuid NOT NULL,
    position        int NOT NULL DEFAULT 0,
    PRIMARY KEY (board_id, status_id),
    FOREIGN KEY (board_id, column_id) REFERENCES board_columns (board_id, id) ON DELETE CASCADE,
    FOREIGN KEY (project_id, board_id) REFERENCES boards (project_id, id) ON DELETE CASCADE,
    FOREIGN KEY (project_id, status_id) REFERENCES statuses (project_id, id) ON DELETE CASCADE
);
CREATE INDEX board_column_statuses_status_idx ON board_column_statuses (status_id);

-- Per-board card order (boards with ordering = 'board'), same format as
-- issues.rank (see work::rank). Issues without a row sort last, in project
-- order, and get one appended when the board is next reordered.
CREATE TABLE board_ranks (
    board_id        uuid NOT NULL REFERENCES boards (id) ON DELETE CASCADE,
    issue_id        uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    rank            text COLLATE "C" NOT NULL CHECK (rank ~ '^[0-9a-z]{12}$'),
    PRIMARY KEY (board_id, issue_id),
    CONSTRAINT board_ranks_rank_key UNIQUE (board_id, rank) DEFERRABLE INITIALLY IMMEDIATE
);
CREATE INDEX board_ranks_issue_idx ON board_ranks (issue_id);

CREATE TABLE sprints (
    id              uuid PRIMARY KEY,
    board_id        uuid NOT NULL REFERENCES boards (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL,
    number          int NOT NULL,
    name            text NOT NULL,
    goal            text NOT NULL DEFAULT '',
    state           text NOT NULL DEFAULT 'future' CHECK (state IN ('future', 'active', 'closed')),
    start_date      date,
    end_date        date,
    started_at      timestamptz,
    completed_at    timestamptz,
    -- Snapshots: committed at start, completed/incomplete at completion.
    committed_count int,
    committed_points double precision,
    completed_count int,
    completed_points double precision,
    incomplete_count int,
    incomplete_points double precision,
    -- {completed: [issue ids], incomplete: [issue ids], moved_to: sprint id | null}
    snapshot        jsonb,
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (project_id, board_id) REFERENCES boards (project_id, id) ON DELETE CASCADE,
    UNIQUE (board_id, number),
    CHECK (start_date IS NULL OR end_date IS NULL OR start_date <= end_date),
    CHECK (state = 'future' OR (start_date IS NOT NULL AND end_date IS NOT NULL AND started_at IS NOT NULL)),
    CHECK (state <> 'closed' OR completed_at IS NOT NULL)
);
CREATE INDEX sprints_board_idx ON sprints (board_id, state, number);
CREATE INDEX sprints_project_state_idx ON sprints (project_id, state);

-- Membership of open (future or active) sprints: an issue is in at most one.
-- Closed sprints keep their issues in `sprints.snapshot`; every membership
-- change is also recorded in issue_history (field 'sprint').
CREATE TABLE sprint_issues (
    issue_id        uuid PRIMARY KEY,
    sprint_id       uuid NOT NULL REFERENCES sprints (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL,
    added_at        timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (project_id, issue_id) REFERENCES issues (project_id, id) ON DELETE CASCADE
);
CREATE INDEX sprint_issues_sprint_idx ON sprint_issues (sprint_id);

-- Reports find the issues that were ever in a sprint from its history.
CREATE INDEX issue_history_sprint_new_idx ON issue_history ((new_value ->> 'id'))
    WHERE field = 'sprint';
CREATE INDEX issue_history_sprint_old_idx ON issue_history ((old_value ->> 'id'))
    WHERE field = 'sprint';
