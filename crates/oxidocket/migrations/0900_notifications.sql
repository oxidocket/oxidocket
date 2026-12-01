-- Notifications: in-app inbox entries produced in the background from issue
-- activity (mentions, assignments, comments, changes, resolution), and each
-- user's choice of which of those they want. Owned by the notifications
-- feature (0900 range).

-- One inbox entry per (user, issue, actor) burst: further events by the same
-- actor on the same issue within a few minutes fold into the unread entry.
CREATE TABLE notifications (
    id              uuid PRIMARY KEY,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    issue_id        uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    actor_id        uuid REFERENCES users (id) ON DELETE SET NULL,
    -- Why: any of mentioned, assigned, commented, updated, resolved.
    reasons         text[] NOT NULL,
    -- Issue fields that changed (for `updated`).
    fields          text[] NOT NULL DEFAULT '{}',
    -- The latest comment involved, if any.
    comment_id      uuid REFERENCES comments (id) ON DELETE SET NULL,
    -- How many events were folded into this entry.
    events          int NOT NULL DEFAULT 1,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    read_at         timestamptz,
    CHECK (reasons <@ ARRAY['mentioned', 'assigned', 'commented', 'updated', 'resolved']::text[]
           AND cardinality(reasons) > 0)
);
CREATE INDEX notifications_inbox_idx ON notifications (user_id, updated_at DESC, id DESC);
CREATE INDEX notifications_unread_idx ON notifications (user_id, issue_id, actor_id) WHERE read_at IS NULL;
CREATE INDEX notifications_issue_idx ON notifications (issue_id);

-- Which kinds of notification a user wants. No row: everything.
CREATE TABLE notification_settings (
    user_id         uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    mentioned       boolean NOT NULL DEFAULT true,
    assigned        boolean NOT NULL DEFAULT true,
    commented       boolean NOT NULL DEFAULT true,
    updated         boolean NOT NULL DEFAULT true,
    resolved        boolean NOT NULL DEFAULT true,
    updated_at      timestamptz NOT NULL DEFAULT now()
);

-- Activity events already turned into notifications: the producing job is
-- retried after failures, and this keeps it idempotent.
CREATE TABLE notification_events (
    id              uuid PRIMARY KEY,
    processed_at    timestamptz NOT NULL DEFAULT now()
);
