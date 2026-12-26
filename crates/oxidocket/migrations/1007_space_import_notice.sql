-- A third notice about a personal space: someone else imported it for its owner.
-- Like the one about a space that was given away, it is about nothing else.
ALTER TABLE notifications
    DROP CONSTRAINT notifications_about_one_thing,
    DROP CONSTRAINT notifications_reasons_check,
    ADD CONSTRAINT notifications_about_one_thing CHECK (
        CASE WHEN 'space_opened' = ANY (reasons)
             THEN space_access_id IS NOT NULL AND num_nonnulls(issue_id, page_id, page_ids) = 0
             WHEN reasons && ARRAY['space_reassigned', 'space_imported']
             THEN num_nonnulls(issue_id, page_id, page_ids, space_access_id) = 0
             ELSE num_nonnulls(issue_id, page_id, page_ids) = 1 AND space_access_id IS NULL END),
    ADD CONSTRAINT notifications_reasons_check
        CHECK (reasons <@ ARRAY['mentioned', 'assigned', 'commented', 'updated', 'resolved',
                                'space_opened', 'space_reassigned', 'space_imported']::text[]
               AND cardinality(reasons) > 0);
