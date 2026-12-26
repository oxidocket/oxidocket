-- Notifications about a page: someone is mentioned in it. After 1003, which
-- made room for notifications that are not about an issue: the two about a
-- personal space stay as they are there.
ALTER TABLE notifications DROP CONSTRAINT notifications_about_one_thing;
ALTER TABLE notifications
    -- `project_id` is where the page is now: it follows a page that moves.
    ADD COLUMN page_id uuid REFERENCES pages (id) ON DELETE CASCADE,
    -- Or many mentions in pages of the project by one author, in one entry:
    -- this names the entry in `notification_pages`, also when its `id` changes.
    ADD COLUMN bundle uuid UNIQUE,
    -- When something was last added to it. `updated_at` is when that happened.
    ADD COLUMN arrived_at timestamptz NOT NULL DEFAULT now(),
    ADD CONSTRAINT notifications_about_one_thing CHECK (
        CASE WHEN 'space_opened' = ANY (reasons)
             THEN space_access_id IS NOT NULL AND num_nonnulls(issue_id, page_id, bundle) = 0
             WHEN 'space_reassigned' = ANY (reasons)
             THEN num_nonnulls(issue_id, page_id, bundle, space_access_id) = 0
             ELSE num_nonnulls(issue_id, page_id, bundle) = 1 AND space_access_id IS NULL END),
    -- Who may see an entry depends on this and on the project alone (and on
    -- the page being there).
    ADD COLUMN area text NOT NULL GENERATED ALWAYS AS (
        CASE WHEN issue_id IS NOT NULL THEN 'tickets'
             WHEN page_id IS NOT NULL OR bundle IS NOT NULL THEN 'pages'
             ELSE 'notices' END) STORED;
-- One unread entry per person, page and author, as for issues.
CREATE UNIQUE INDEX notifications_unread_page_key ON notifications (user_id, page_id, actor_id)
    WHERE read_at IS NULL AND page_id IS NOT NULL;
CREATE INDEX notifications_page_idx ON notifications (page_id, user_id) WHERE page_id IS NOT NULL;
-- The entry of many: one unread per person, author and project.
CREATE UNIQUE INDEX notifications_unread_bundle_key ON notifications (user_id, actor_id, project_id)
    WHERE read_at IS NULL AND bundle IS NOT NULL;
-- How many entries of their own an author has with someone.
CREATE INDEX notifications_unread_by_idx ON notifications (user_id, actor_id)
    WHERE read_at IS NULL AND page_id IS NOT NULL;
-- As in 0901, but it no longer starts with the person: without fresh
-- statistics, PostgreSQL would take it for everything that is unread.
DROP INDEX notifications_unread_key;
CREATE UNIQUE INDEX notifications_unread_key ON notifications (issue_id, user_id, actor_id)
    WHERE read_at IS NULL;
-- The inbox and the badge jump from one area of a project to the next, and
-- read the entries of those that their reader can see only.
DROP INDEX notifications_inbox_idx;
CREATE INDEX notifications_inbox_idx ON notifications (user_id, area, project_id, updated_at, id);
CREATE INDEX notifications_unread_idx ON notifications (user_id, area, project_id, updated_at, id)
    WHERE read_at IS NULL;

-- The pages of an entry of many, and when its reader was mentioned in each.
CREATE TABLE notification_pages (
    bundle          uuid NOT NULL REFERENCES notifications (bundle) ON DELETE CASCADE,
    page_id         uuid NOT NULL REFERENCES pages (id) ON DELETE CASCADE,
    mentioned_at    timestamptz NOT NULL,
    PRIMARY KEY (bundle, page_id)
);
CREATE INDEX notification_pages_newest_idx ON notification_pages (bundle, mentioned_at, page_id);
CREATE INDEX notification_pages_page_idx ON notification_pages (page_id, mentioned_at);

-- Background jobs take turns by who caused them and by kind (`coord::jobs`).
-- Not `created_by`, which administrators and the person can read.
ALTER TABLE jobs
    -- All zeros: the server itself.
    ADD COLUMN caused_by uuid NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000',
    ADD COLUMN claimed_at timestamptz;
DROP INDEX jobs_claim_idx;
CREATE INDEX jobs_turn_idx ON jobs (caused_by, kind, run_at) WHERE status = 'queued';
CREATE INDEX jobs_claimed_idx ON jobs (caused_by, kind, claimed_at) WHERE claimed_at IS NOT NULL;
