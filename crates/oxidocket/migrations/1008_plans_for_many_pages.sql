-- Thousands of pages can be moved or deleted right after an import, when what
-- PostgreSQL knows about the tables is from before: that they have hardly a row.
-- It then compares every row of a join with every other. So what is done for many
-- pages has no joins: it looks up a list of ids in one table at a time (see
-- docs/ARCHITECTURE.md, Database).

-- The references of a text, and those to a file, each have an index that is of no
-- use for the other. Before, a lookup by text could read all of the primary key.
ALTER TABLE attachment_refs DROP CONSTRAINT attachment_refs_pkey,
    ADD PRIMARY KEY (owner_table, owner_id, attachment_id);
DROP INDEX attachment_refs_owner_idx;
CREATE INDEX attachment_refs_attachment_idx ON attachment_refs (attachment_id);

-- As in 0903, without the join.
CREATE OR REPLACE FUNCTION attachment_refs_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids uuid[] := ARRAY(SELECT id FROM deleted);
    files uuid[] := ARRAY(SELECT DISTINCT attachment_id FROM attachment_refs
                           WHERE owner_table = owner AND owner_id = ANY(ids));
BEGIN
    PERFORM 1 FROM attachments WHERE id = ANY(files) ORDER BY id FOR KEY SHARE;
    DELETE FROM attachment_refs WHERE owner_table = owner AND owner_id = ANY(ids);
    RETURN NULL;
END
$$;

-- As in 0902, without the join.
CREATE OR REPLACE FUNCTION pi_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids text[] := ARRAY(SELECT id::text FROM deleted);
BEGIN
    DELETE FROM pi_values WHERE owner_table = owner AND owner_id = ANY(ids);
    RETURN NULL;
END
$$;

-- As in 1004, but it looks through the text once, however many ids there are. So
-- it can be called for many texts with all of them.
CREATE OR REPLACE FUNCTION attachment_ids_replace(body text, old uuid[], new uuid[]) RETURNS text
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    found uuid;
    place int;
BEGIN
    FOR found IN
        SELECT DISTINCT m[1]::uuid
          FROM regexp_matches(body, '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'gi') AS m
    LOOP
        place := array_position(old, found);
        IF place IS NOT NULL THEN
            body := regexp_replace(body, found::text, new[place]::text, 'gi');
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
    v_bundles := ARRAY(SELECT DISTINCT bundle FROM notification_pages WHERE page_id = ANY (v_pages));
    PERFORM 1 FROM notifications WHERE id = ANY (ARRAY(
            SELECT id FROM notifications WHERE page_id = ANY (v_pages)
            UNION
            SELECT e.id FROM notifications n
              JOIN notifications e ON e.user_id = n.user_id AND e.actor_id = n.actor_id AND e.bundle IS NOT NULL
                                  AND (e.id = n.id OR (e.read_at IS NULL AND e.project_id = ANY (v_projects)))
             WHERE n.bundle = ANY (v_bundles)))
      ORDER BY id FOR UPDATE;

    FOR v_project, v_pages IN
        SELECT p.project_id, array_agg(p.id) FROM unnest(v_pages, v_projects, v_moved) AS p(id, project_id, moved)
         WHERE p.moved GROUP BY 1 ORDER BY 1
    LOOP
        UPDATE notifications SET project_id = v_project WHERE page_id = ANY (v_pages);
        -- An unread entry joins the one that its reader has in the project, if any.
        WITH source AS MATERIALIZED (
            SELECT n.bundle, gen_random_uuid() AS new_bundle, n.user_id, n.actor_id, n.read_at,
                   min(m.mentioned_at) AS first, max(m.mentioned_at) AS last
              FROM notification_pages m JOIN notifications n ON n.bundle = m.bundle
             WHERE m.page_id = ANY (v_pages) AND n.bundle = ANY (v_bundles) AND n.project_id <> v_project
             GROUP BY n.id
        ), target AS (
            INSERT INTO notifications AS n (id, user_id, bundle, project_id, actor_id, reasons, created_at, updated_at, read_at)
            SELECT gen_random_uuid(), user_id, new_bundle, v_project, actor_id, ARRAY['mentioned'], first, last, read_at
              FROM source ORDER BY user_id, actor_id
            ON CONFLICT (user_id, actor_id, project_id) WHERE read_at IS NULL AND bundle IS NOT NULL
            DO UPDATE SET id = EXCLUDED.id, updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at)
            RETURNING n.bundle, n.user_id, n.actor_id, n.read_at
        ), gone AS (
            UPDATE notification_pages m SET bundle = target.bundle
              FROM source JOIN target ON target.bundle = source.new_bundle
                                OR (source.read_at IS NULL AND target.read_at IS NULL
                                    AND (target.user_id, target.actor_id) = (source.user_id, source.actor_id))
             WHERE m.bundle = source.bundle AND m.page_id = ANY (v_pages)
            RETURNING source.bundle
        )
        SELECT array_agg(DISTINCT bundle) INTO v_left FROM gone;
        DELETE FROM notifications n WHERE bundle = ANY (v_left)
           AND NOT EXISTS (SELECT 1 FROM notification_pages m WHERE m.bundle = n.bundle);
    END LOOP;
    RETURN NULL;
END
$$;
