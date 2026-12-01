-- Work tracking: issue types, workflows (statuses + transitions), issues,
-- history, comments, links and watchers. Owned by the work team (0300-0499).

ALTER TABLE projects
    -- Last allocated issue number. Incremented with UPDATE ... RETURNING, whose
    -- row lock makes key allocation safe under concurrency.
    ADD COLUMN issue_seq bigint NOT NULL DEFAULT 0,
    ADD COLUMN created_by uuid REFERENCES users (id) ON DELETE SET NULL,
    -- false: any status may move to any other; true: only workflow_transitions.
    ADD COLUMN transitions_restricted boolean NOT NULL DEFAULT false;

CREATE TABLE issue_types (
    id              uuid PRIMARY KEY,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name            text NOT NULL,
    description     text NOT NULL DEFAULT '',
    icon            text NOT NULL,
    color           text NOT NULL,
    -- Hierarchy: a parent's level must be greater than its child's
    -- (Epic 1 > Story/Task/Bug 0 > Sub-task -1). This makes cycles impossible.
    level           smallint NOT NULL DEFAULT 0,
    position        int NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, id)
);
CREATE UNIQUE INDEX issue_types_name_key ON issue_types (project_id, lower(name));

CREATE TABLE statuses (
    id              uuid PRIMARY KEY,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    name            text NOT NULL,
    category        text NOT NULL CHECK (category IN ('todo', 'in_progress', 'done')),
    color           text NOT NULL,
    position        int NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, id)
);
CREATE UNIQUE INDEX statuses_name_key ON statuses (project_id, lower(name));

CREATE TABLE workflow_transitions (
    project_id      uuid NOT NULL,
    from_status_id  uuid NOT NULL,
    to_status_id    uuid NOT NULL,
    PRIMARY KEY (from_status_id, to_status_id),
    FOREIGN KEY (project_id, from_status_id) REFERENCES statuses (project_id, id) ON DELETE CASCADE,
    FOREIGN KEY (project_id, to_status_id) REFERENCES statuses (project_id, id) ON DELETE CASCADE,
    CHECK (from_status_id <> to_status_id)
);
CREATE INDEX workflow_transitions_project_idx ON workflow_transitions (project_id);

CREATE TABLE issues (
    id              uuid PRIMARY KEY,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    number          bigint NOT NULL,
    type_id         uuid NOT NULL,
    status_id       uuid NOT NULL,
    summary         text NOT NULL,
    description     text NOT NULL DEFAULT '',
    priority        text NOT NULL DEFAULT 'medium'
                    CHECK (priority IN ('lowest', 'low', 'medium', 'high', 'highest')),
    assignee_id     uuid REFERENCES users (id) ON DELETE SET NULL,
    reporter_id     uuid REFERENCES users (id) ON DELETE SET NULL,
    labels          text[] NOT NULL DEFAULT '{}',
    due_date        date,
    estimate        double precision CHECK (estimate >= 0),
    parent_id       uuid,
    -- Fractional rank for drag-and-drop ordering. Exact decimal: a new rank
    -- between two others is their shortest separating decimal (rank_between).
    rank            numeric NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    resolved_at     timestamptz,
    UNIQUE (project_id, number),
    UNIQUE (project_id, id),
    UNIQUE (project_id, rank),
    -- Composite keys keep types, statuses and parents inside the same project.
    FOREIGN KEY (project_id, type_id) REFERENCES issue_types (project_id, id),
    FOREIGN KEY (project_id, status_id) REFERENCES statuses (project_id, id),
    FOREIGN KEY (project_id, parent_id) REFERENCES issues (project_id, id) ON DELETE SET NULL (parent_id),
    CHECK (parent_id IS NULL OR parent_id <> id)
);
CREATE INDEX issues_status_idx ON issues (project_id, status_id);
CREATE INDEX issues_type_idx ON issues (project_id, type_id);
CREATE INDEX issues_updated_idx ON issues (project_id, updated_at DESC, id);
CREATE INDEX issues_created_idx ON issues (project_id, created_at DESC, id);
CREATE INDEX issues_assignee_idx ON issues (assignee_id);
CREATE INDEX issues_reporter_idx ON issues (reporter_id);
CREATE INDEX issues_parent_idx ON issues (parent_id);
CREATE INDEX issues_labels_idx ON issues USING gin (labels);

-- Shortest decimal strictly between lo and hi (either may be NULL = open end).
CREATE FUNCTION rank_between(lo numeric, hi numeric) RETURNS numeric
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    mid numeric;
    candidate numeric;
    places int := 0;
BEGIN
    IF lo IS NULL AND hi IS NULL THEN
        RETURN 1;
    ELSIF lo IS NULL THEN
        RETURN floor(hi) - 1;
    ELSIF hi IS NULL THEN
        RETURN floor(lo) + 1;
    ELSIF lo >= hi THEN
        RAISE EXCEPTION 'rank_between: % is not below %', lo, hi;
    END IF;
    mid := (lo + hi) * 0.5;  -- exact: multiplying by 0.5 never rounds
    LOOP
        candidate := round(mid, places);
        IF candidate > lo AND candidate < hi THEN
            RETURN trim_scale(candidate);
        END IF;
        places := places + 1;
    END LOOP;
END
$$;

-- Field-level change history (who, when, field, old, new).
CREATE TABLE issue_history (
    id              bigserial PRIMARY KEY,
    issue_id        uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    actor_id        uuid REFERENCES users (id) ON DELETE SET NULL,
    at              timestamptz NOT NULL DEFAULT now(),
    field           text NOT NULL,
    old_value       jsonb,
    new_value       jsonb
);
CREATE INDEX issue_history_issue_idx ON issue_history (issue_id, at, id);

CREATE TABLE comments (
    id              uuid PRIMARY KEY,
    issue_id        uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    author_id       uuid REFERENCES users (id) ON DELETE SET NULL,
    body            text NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX comments_issue_idx ON comments (issue_id, created_at, id);

-- Directed links. "relates" is symmetric and stored once per pair.
CREATE TABLE issue_links (
    id              uuid PRIMARY KEY,
    source_id       uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    target_id       uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    kind            text NOT NULL CHECK (kind IN ('blocks', 'relates', 'duplicates')),
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    CHECK (source_id <> target_id),
    UNIQUE (source_id, target_id, kind)
);
CREATE INDEX issue_links_target_idx ON issue_links (target_id);
CREATE UNIQUE INDEX issue_links_relates_key ON issue_links
    (LEAST(source_id, target_id), GREATEST(source_id, target_id)) WHERE kind = 'relates';

CREATE TABLE issue_watchers (
    issue_id        uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    added_at        timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (issue_id, user_id)
);
CREATE INDEX issue_watchers_user_idx ON issue_watchers (user_id);
