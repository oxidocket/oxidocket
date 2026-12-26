-- Notifications about a page: someone is mentioned in it. After 1003, which
-- made room for notifications that are not about an issue: the two about a
-- personal space stay as they are there.
ALTER TABLE notifications DROP CONSTRAINT notifications_about_one_thing;
ALTER TABLE notifications
    -- `project_id` is where the page was then; it may have moved since.
    ADD COLUMN page_id uuid REFERENCES pages (id) ON DELETE CASCADE,
    -- Or many mentions in pages of the project by one author, in one entry:
    -- `events` is how many, and these are the newest of the pages. One that is
    -- deleted for good stays here, and is not found.
    ADD COLUMN page_ids uuid[] CHECK (cardinality(page_ids) BETWEEN 1 AND events),
    ADD CONSTRAINT notifications_about_one_thing CHECK (
        CASE WHEN 'space_opened' = ANY (reasons)
             THEN space_access_id IS NOT NULL AND num_nonnulls(issue_id, page_id, page_ids) = 0
             WHEN 'space_reassigned' = ANY (reasons)
             THEN num_nonnulls(issue_id, page_id, page_ids, space_access_id) = 0
             ELSE num_nonnulls(issue_id, page_id, page_ids) = 1 AND space_access_id IS NULL END);
-- One unread entry per person, page and author, as for issues.
CREATE UNIQUE INDEX notifications_unread_page_key ON notifications (user_id, page_id, actor_id)
    WHERE read_at IS NULL AND page_id IS NOT NULL;
CREATE INDEX notifications_page_idx ON notifications (page_id, user_id) WHERE page_id IS NOT NULL;
-- The entry of many: one unread per person, author and project.
CREATE UNIQUE INDEX notifications_unread_pages_key ON notifications (user_id, actor_id, project_id)
    WHERE read_at IS NULL AND page_ids IS NOT NULL;
CREATE INDEX notifications_pages_idx ON notifications (user_id, actor_id, updated_at)
    WHERE page_ids IS NOT NULL;
-- How many entries of their own an author has with someone.
CREATE INDEX notifications_unread_by_idx ON notifications (user_id, actor_id)
    WHERE read_at IS NULL AND page_id IS NOT NULL;
-- The badge counts the newest unread entries.
CREATE INDEX notifications_unread_idx ON notifications (user_id, updated_at DESC, id DESC)
    WHERE read_at IS NULL;

-- When the last deliveries of someone's activity are due (`notifications::queue`).
CREATE INDEX jobs_fanout_by_actor_idx ON jobs ((payload ->> 'actor_id'), run_at DESC)
    WHERE status = 'queued' AND kind = 'notifications.fanout';
