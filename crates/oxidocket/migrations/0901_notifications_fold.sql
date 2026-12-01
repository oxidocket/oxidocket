-- One unread notification per (person, issue, actor): every event by that
-- actor folds into it until it is read. The unique index makes folding a
-- single INSERT ... ON CONFLICT, safe under concurrent fan-out jobs.

-- Fold any duplicates left by the earlier time-window rule into the newest.
WITH ranked AS (
    SELECT id, row_number() OVER (PARTITION BY user_id, issue_id, actor_id
                                  ORDER BY updated_at DESC, id DESC) AS n
      FROM notifications
     WHERE read_at IS NULL AND actor_id IS NOT NULL
)
UPDATE notifications SET read_at = now()
 WHERE id IN (SELECT id FROM ranked WHERE n > 1);

DROP INDEX notifications_unread_idx;
CREATE UNIQUE INDEX notifications_unread_key ON notifications (user_id, issue_id, actor_id)
    WHERE read_at IS NULL;

-- How many of the folded events were comments (the rest were edits), so the
-- inbox can say "3 comments" or "4 updates".
ALTER TABLE notifications ADD COLUMN comments int NOT NULL DEFAULT 0;
