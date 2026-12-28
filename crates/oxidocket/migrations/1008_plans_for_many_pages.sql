-- Thousands of pages can be moved or deleted right after an import, when what
-- PostgreSQL knows about the tables is from before: that they have hardly a row.
-- It then compares every row of a join with every other. So what is done for many
-- pages has no joins: it looks up a list of ids in one table at a time. And
-- `EXECUTE` plans that for the ids there are: with a plan for any ids, PostgreSQL
-- can look through the list for each row (see docs/ARCHITECTURE.md, Database).

-- The references of a text, and those to a file, each have an index that is of no
-- use for the other. Before, a lookup by text could read all of the primary key.
ALTER TABLE attachment_refs DROP CONSTRAINT attachment_refs_pkey,
    ADD PRIMARY KEY (owner_table, owner_id, attachment_id);
DROP INDEX attachment_refs_owner_idx;
CREATE INDEX attachment_refs_attachment_idx ON attachment_refs (attachment_id);

-- When a page goes, its foreign key looks for versions, page by page. The unique
-- index is so large beside the versions that PostgreSQL can think it cheaper to read
-- them all each time. This one holds a page once for all its versions.
CREATE INDEX page_versions_page_idx ON page_versions (page_id);

-- As in 0903, without the join.
CREATE OR REPLACE FUNCTION attachment_refs_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids uuid[] := ARRAY(SELECT id FROM deleted);
    files uuid[];
BEGIN
    EXECUTE 'SELECT ARRAY(SELECT DISTINCT attachment_id FROM attachment_refs
                           WHERE owner_table = $1 AND owner_id = ANY($2))' INTO files USING owner, ids;
    EXECUTE 'SELECT 1 FROM attachments WHERE id = ANY($1) ORDER BY id FOR KEY SHARE' USING files;
    EXECUTE 'DELETE FROM attachment_refs WHERE owner_table = $1 AND owner_id = ANY($2)' USING owner, ids;
    RETURN NULL;
END
$$;

-- As in 1004.
CREATE OR REPLACE FUNCTION attachment_mentions_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids uuid[] := ARRAY(SELECT id FROM deleted);
BEGIN
    EXECUTE 'DELETE FROM attachment_mentions WHERE owner_table = $1 AND owner_id = ANY($2)' USING owner, ids;
    RETURN NULL;
END
$$;

-- As in 0903, without the join.
CREATE OR REPLACE FUNCTION attachment_contents_delete() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    ids uuid[] := ARRAY(SELECT DISTINCT content_id FROM deleted);
    used uuid[];
BEGIN
    EXECUTE 'SELECT 1 FROM attachment_contents WHERE id = ANY($1) ORDER BY id FOR UPDATE' USING ids;
    EXECUTE 'SELECT ARRAY(SELECT content_id FROM attachments WHERE content_id = ANY($1))' INTO used USING ids;
    EXECUTE 'DELETE FROM attachment_contents WHERE id = ANY($1) AND id <> ALL($2)' USING ids, used;
    RETURN NULL;
END
$$;

-- As in 0905, without the join.
CREATE OR REPLACE FUNCTION pi_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids text[] := ARRAY(SELECT id::text FROM deleted);
BEGIN
    EXECUTE 'DELETE FROM pi_values WHERE owner_table = $1 AND owner_id = ANY($2)' USING owner, ids;
    RETURN NULL;
END
$$;

-- As in 1001, without the join.
CREATE OR REPLACE FUNCTION page_versions_bytes_update() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    pages uuid[];
    sums jsonb;
BEGIN
    SELECT array_agg(page_id), jsonb_object_agg(page_id, bytes) INTO pages, sums
      FROM (SELECT page_id, (CASE TG_OP WHEN 'INSERT' THEN 1 ELSE -1 END)
                            * sum(octet_length(title) + octet_length(body))::bigint AS bytes
              FROM changed GROUP BY page_id) c;
    EXECUTE 'UPDATE pages SET versions_bytes = versions_bytes + ($2 ->> id::text)::bigint WHERE id = ANY($1)'
      USING pages, sums;
    RETURN NULL;
END
$$;

-- As in 1004, for the ids that are keys in `ids` ({old: new}). It looks through
-- the text once, however many there are, and changes nothing without any.
DROP FUNCTION attachment_ids_replace(text, uuid[], uuid[]);
CREATE FUNCTION attachment_ids_replace(body text, ids jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    found text;
BEGIN
    FOR found IN
        SELECT DISTINCT lower(m[1])
          FROM regexp_matches(body, '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'gi') AS m
    LOOP
        IF ids ? found THEN
            body := regexp_replace(body, found, ids ->> found, 'gi');
        END IF;
    END LOOP;
    RETURN body;
END
$$;

-- As in 1005, without the joins of what can be many.
CREATE OR REPLACE FUNCTION notifications_follow_pages() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    v_pages uuid[];
    v_projects uuid[];
    v_before uuid[];
    v_moved boolean[];
    v_project uuid;
    v_left uuid[];
    v_bundles uuid[];
    v_entries uuid[];
    v_used uuid[];
BEGIN
    -- Without a join, as above.
    SELECT array_agg(id), array_agg(project_id), array_agg(before), array_agg(moved)
      INTO v_pages, v_projects, v_before, v_moved
      FROM (SELECT id, (array_agg(project_id) FILTER (WHERE is_new))[1] AS project_id,
                   (array_agg(project_id) FILTER (WHERE NOT is_new))[1] AS before,
                   count(DISTINCT project_id) > 1 AS moved,
                   bool_or(NOT is_new AND deleted_at IS NOT NULL) AND bool_or(is_new AND deleted_at IS NULL) AS restored
              FROM (SELECT id, project_id, deleted_at, true AS is_new FROM written
                    UNION ALL SELECT id, project_id, deleted_at, false FROM replaced) p
             GROUP BY id) p
     WHERE moved OR restored;
    IF v_pages IS NULL THEN
        RETURN NULL;
    END IF;
    -- First the areas, those that the pages leave as well: jobs that tell of
    -- pages there take them before the entries, so one waits for the other.
    INSERT INTO notification_areas AS a (user_id, project_id, area, updated_at)
    SELECT e.user_id, p.project_id, 'pages', max(e.updated_at)
      FROM (SELECT * FROM unnest(v_pages, v_projects) UNION SELECT * FROM unnest(v_pages, v_before)) AS p(id, project_id)
     CROSS JOIN LATERAL (
            SELECT n.user_id, n.updated_at FROM notifications n WHERE n.page_id = p.id
            UNION ALL
            SELECT n.user_id, n.updated_at
              FROM notification_pages m JOIN notifications n ON n.bundle = m.bundle
             WHERE m.page_id = p.id) e
     GROUP BY 1, 2 ORDER BY 1, 2
        ON CONFLICT (user_id, project_id, area)
        DO UPDATE SET shown = true, unread = true, updated_at = GREATEST(a.updated_at, EXCLUDED.updated_at);

    -- Then all entries that change, by id, as whoever marks some of them read:
    -- those about the pages, and those of many that their places go to.
    EXECUTE 'SELECT ARRAY(SELECT DISTINCT bundle FROM notification_pages WHERE page_id = ANY ($1))'
       INTO v_bundles USING v_pages;
    EXECUTE 'SELECT ARRAY(
            SELECT id FROM notifications WHERE page_id = ANY ($1)
            UNION
            SELECT e.id FROM notifications n
              JOIN notifications e ON e.user_id = n.user_id AND e.actor_id = n.actor_id AND e.bundle IS NOT NULL
                                  AND (e.id = n.id OR (e.read_at IS NULL AND e.project_id = ANY ($2)))
             WHERE n.bundle = ANY ($3))' INTO v_entries USING v_pages, v_projects, v_bundles;
    EXECUTE 'SELECT 1 FROM notifications WHERE id = ANY ($1) ORDER BY id FOR UPDATE' USING v_entries;

    FOR v_project, v_pages IN
        SELECT p.project_id, array_agg(p.id) FROM unnest(v_pages, v_projects, v_moved) AS p(id, project_id, moved)
         WHERE p.moved GROUP BY 1 ORDER BY 1
    LOOP
        EXECUTE 'UPDATE notifications SET project_id = $2 WHERE page_id = ANY ($1)' USING v_pages, v_project;
        -- An unread entry joins the one that its reader has in the project, if any.
        EXECUTE $q$WITH source AS MATERIALIZED (
            SELECT n.bundle, gen_random_uuid() AS new_bundle, n.user_id, n.actor_id, n.read_at,
                   min(m.mentioned_at) AS first, max(m.mentioned_at) AS last
              FROM notification_pages m JOIN notifications n ON n.bundle = m.bundle
             WHERE m.page_id = ANY ($1) AND n.bundle = ANY ($2) AND n.project_id <> $3
             GROUP BY n.id
        ), target AS (
            INSERT INTO notifications AS n (id, user_id, bundle, project_id, actor_id, reasons, created_at, updated_at, read_at)
            SELECT gen_random_uuid(), user_id, new_bundle, $3, actor_id, ARRAY['mentioned'], first, last, read_at
              FROM source ORDER BY user_id, actor_id
            ON CONFLICT (user_id, actor_id, project_id) WHERE read_at IS NULL AND bundle IS NOT NULL
            DO UPDATE SET id = EXCLUDED.id, updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at)
            RETURNING n.bundle, n.user_id, n.actor_id, n.read_at
        ), gone AS (
            UPDATE notification_pages m SET bundle = target.bundle
              FROM source JOIN target ON target.bundle = source.new_bundle
                                OR (source.read_at IS NULL AND target.read_at IS NULL
                                    AND (target.user_id, target.actor_id) = (source.user_id, source.actor_id))
             WHERE m.bundle = source.bundle AND m.page_id = ANY ($1)
            RETURNING source.bundle
        )
        SELECT array_agg(DISTINCT bundle) FROM gone$q$ INTO v_left USING v_pages, v_bundles, v_project;
        EXECUTE 'SELECT ARRAY(SELECT DISTINCT bundle FROM notification_pages WHERE bundle = ANY ($1))'
           INTO v_used USING v_left;
        EXECUTE 'DELETE FROM notifications WHERE bundle = ANY ($1) AND bundle <> ALL ($2)' USING v_left, v_used;
    END LOOP;
    RETURN NULL;
END
$$;
