-- Notifications about a page: someone is mentioned in it. After 1003, which
-- made room for notifications that are not about an issue: the two about a
-- personal space stay as they are there.
ALTER TABLE notifications DROP CONSTRAINT notifications_about_one_thing;
ALTER TABLE notifications
    -- `project_id` is where the page was then; it may have moved since.
    ADD COLUMN page_id uuid REFERENCES pages (id) ON DELETE CASCADE,
    -- One of many mentions in pages by the same author: the newest that the
    -- reader can see stands for the others (`crate::notifications`).
    ADD COLUMN folded boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT notifications_about_one_thing CHECK (
        CASE WHEN 'space_opened' = ANY (reasons)
             THEN space_access_id IS NOT NULL AND num_nonnulls(issue_id, page_id) = 0
             WHEN 'space_reassigned' = ANY (reasons)
             THEN num_nonnulls(issue_id, page_id, space_access_id) = 0
             ELSE num_nonnulls(issue_id, page_id) = 1 AND space_access_id IS NULL END);
-- One unread entry per person, page and author, as for issues.
CREATE UNIQUE INDEX notifications_unread_page_key ON notifications (user_id, page_id, actor_id)
    WHERE read_at IS NULL AND page_id IS NOT NULL;
CREATE INDEX notifications_page_idx ON notifications (page_id, user_id) WHERE page_id IS NOT NULL;
CREATE INDEX notifications_folded_idx ON notifications (user_id, actor_id, updated_at DESC, id DESC)
    WHERE folded;
