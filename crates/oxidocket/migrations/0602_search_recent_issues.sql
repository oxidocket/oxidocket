-- Search: issues each user viewed recently (Home's "Recently viewed" and
-- the command palette). Owned by the search team (0600-0699).
-- Only the latest few per user are kept (see search::recent); reading them
-- back filters by current access, so lost access hides them at once.

CREATE TABLE recent_issues (
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    issue_id    uuid NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    viewed_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, issue_id)
);
CREATE INDEX recent_issues_user_idx ON recent_issues (user_id, viewed_at DESC);
