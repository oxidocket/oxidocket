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
-- The inbox and the badge read the entries of one area of a project at a time.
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

-- Where a person has entries: the areas (tickets, pages) of projects. So that
-- what is hidden from them costs their inbox and badge nothing, however much it
-- is, an area in which a look found nothing to show is left out until something
-- changes. Never the other way round: what can be shown is always marked here,
-- and whether it is shown is decided when reading (`notifications::look`).
--
-- So that nothing is left out that can be seen, also when both happen at once:
-- * Whoever brings an entry into view marks its area in the same transaction:
--   by the triggers below, or with `notifications::expect`. Marking locks the
--   row even if it is marked already.
-- * Whoever gives access also holds the row of the person, of the project or of
--   the settings until the end (`FOR NO KEY UPDATE`, as any update does). The
--   area may be new, in a transaction that is not committed, and not be found.
-- * Whoever leaves an area out holds all of these first, and only then looks
--   (`notification_areas_hold`). It never waits: what is locked stays marked.
--
-- The order of locks, here as everywhere (docs/ARCHITECTURE.md, Database): the
-- settings, people, projects by id, their content, the rows of this table by
-- person, project and area, and then notifications by id. A trigger that marks
-- the areas of one project has the project locked first, whatever the statement
-- was. One for a person or the settings locks no project: they may be many, and
-- nothing after it may wait for one. What only refers to a person or a project
-- never waits, as nothing locks one of them `FOR UPDATE`. A foreign key that
-- deletes or changes notifications takes them in any order, so whoever deletes
-- what they are about locks them before (`notifications::before_delete`).
CREATE TABLE notification_areas (
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    area        text NOT NULL,
    -- No entry in it is newer.
    updated_at  timestamptz NOT NULL,
    -- There may be something to show, and something unread.
    shown       boolean NOT NULL DEFAULT true,
    unread      boolean NOT NULL DEFAULT true,
    -- Not the person first: a plan that is kept would take this index for their
    -- inbox, and read all that is left out. The indexes below do not have it.
    PRIMARY KEY (project_id, user_id, area)
);
CREATE INDEX notification_areas_shown_idx ON notification_areas (user_id, updated_at, project_id, area) WHERE shown;
CREATE INDEX notification_areas_unread_idx ON notification_areas (user_id, updated_at, project_id, area) WHERE unread;
CREATE INDEX notification_areas_left_out_idx ON notification_areas (user_id, project_id, area) WHERE NOT (shown AND unread);
INSERT INTO notification_areas (user_id, project_id, area, updated_at)
SELECT user_id, project_id, area, max(updated_at) FROM notifications GROUP BY 1, 2, 3;

-- As every index over people: only then does a change of the owner not lock the
-- project `FOR UPDATE`, which would make every reference to it wait.
DROP INDEX projects_space_owner_key;
CREATE UNIQUE INDEX projects_space_owner_key ON projects (owner_id) WHERE owner_id IS NOT NULL;

-- Whether a person can open an area of a project: the one place that decides it
-- for notifications. It is about the person, not about how they ask. A token may
-- reach less than its person, but what it cannot see must never be left out of
-- `notification_areas`: that would hide it from the person as well. So a reader
-- with a token is asked for by a function of its own, and the triggers below and
-- `notifications::settle` always use this one.
CREATE FUNCTION notification_area_open(p_user uuid, p_area text, p_project uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE p_area WHEN 'tickets' THEN ticket_role_of(p_user, p_project) IS NOT NULL
                       WHEN 'pages' THEN page_role_of(p_user, p_project) IS NOT NULL
                       ELSE true END
$$;

-- Of these areas, those that may be left out if there is nothing to show. Look in
-- a statement after this one, so that it sees what was committed until now.
CREATE FUNCTION notification_areas_hold(p_users uuid[], p_areas text[], p_projects uuid[])
RETURNS TABLE (user_id uuid, area text, project_id uuid) LANGUAGE plpgsql AS $$
#variable_conflict use_column
DECLARE
    v_users uuid[];
    v_projects uuid[];
BEGIN
    PERFORM 1 FROM instance_settings FOR SHARE SKIP LOCKED;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    SELECT array_agg(id) INTO v_users FROM (
        SELECT id FROM users WHERE id = ANY (p_users) FOR SHARE SKIP LOCKED) u;
    SELECT array_agg(id) INTO v_projects FROM (
        SELECT id FROM projects WHERE id = ANY (p_projects) FOR SHARE SKIP LOCKED) p;
    RETURN QUERY
    SELECT a.user_id, a.area, a.project_id
      FROM unnest(p_users, p_areas, p_projects) AS x(user_id, area, project_id)
      JOIN unnest(v_users) AS u(id) ON u.id = x.user_id
      JOIN unnest(v_projects) AS p(id) ON p.id = x.project_id
     CROSS JOIN LATERAL (SELECT b.user_id, b.area, b.project_id FROM notification_areas b
                          WHERE b.user_id = x.user_id AND b.project_id = x.project_id AND b.area = x.area
                            FOR UPDATE SKIP LOCKED) a;
END
$$;

-- New entries, and those that changed (but not those that were only read).
CREATE FUNCTION notification_areas_follow() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        -- Without a join: its plan is made for a few rows and kept, and would
        -- compare each of many with every other.
        PERFORM 1 FROM (SELECT id, project_id, updated_at, read_at, true AS is_new FROM written
                        UNION ALL SELECT id, project_id, updated_at, read_at, false FROM replaced) n
          GROUP BY id
         HAVING count(DISTINCT (project_id, updated_at)) > 1
             OR (bool_or(is_new AND read_at IS NULL) AND bool_or(NOT is_new AND read_at IS NOT NULL))
             OR count(*) = 1
          LIMIT 1;
        IF NOT FOUND THEN
            RETURN NULL;
        END IF;
    END IF;
    INSERT INTO notification_areas AS a (user_id, project_id, area, updated_at, unread)
    SELECT user_id, project_id, area, max(updated_at), bool_or(read_at IS NULL)
      FROM written GROUP BY 1, 2, 3 ORDER BY 1, 2, 3
        ON CONFLICT (user_id, project_id, area) DO UPDATE
       SET updated_at = GREATEST(a.updated_at, EXCLUDED.updated_at), shown = true, unread = a.unread OR EXCLUDED.unread
     WHERE NOT a.shown OR a.updated_at < EXCLUDED.updated_at OR (EXCLUDED.unread AND NOT a.unread);
    RETURN NULL;
END
$$;
CREATE TRIGGER notification_areas_new AFTER INSERT ON notifications
    REFERENCING NEW TABLE AS written FOR EACH STATEMENT EXECUTE FUNCTION notification_areas_follow();
CREATE TRIGGER notification_areas_changed AFTER UPDATE ON notifications
    REFERENCING OLD TABLE AS replaced NEW TABLE AS written FOR EACH STATEMENT EXECUTE FUNCTION notification_areas_follow();

-- All that the role functions (`project_role_of` and those it calls,
-- `ticket_role_of`, `page_role_of`) depend on. What lets someone see more must be
-- here. What takes access away is found out by the next look, but where few
-- people are concerned it is done at once: then it costs those who hide a
-- thousand projects from someone, and not the one who opens their inbox.
CREATE FUNCTION notification_areas_expect() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    v_project uuid;
    v_user uuid;
    v_users uuid[];
    v_areas text[];
    v_projects uuid[];
    v_held_users uuid[];
    v_held_areas text[];
BEGIN
    IF TG_TABLE_NAME = 'users' THEN
        -- Nobody can leave out more: this holds the person's row, and below that
        -- of the settings.
        PERFORM 1 FROM notification_areas WHERE user_id = NEW.id AND NOT (shown AND unread)
          ORDER BY project_id, area FOR UPDATE;
        UPDATE notification_areas SET shown = true, unread = true
         WHERE user_id = NEW.id AND NOT (shown AND unread);
        RETURN NULL;
    ELSIF TG_TABLE_NAME = 'instance_settings' THEN
        PERFORM 1 FROM notification_areas
          WHERE project_id IN (SELECT id FROM projects WHERE kind = 'personal') AND NOT (shown AND unread)
          ORDER BY user_id, project_id, area FOR UPDATE;
        UPDATE notification_areas SET shown = true, unread = true
         WHERE project_id IN (SELECT id FROM projects WHERE kind = 'personal') AND NOT (shown AND unread);
        RETURN NULL;
    ELSIF TG_TABLE_NAME = 'projects' THEN
        v_project := NEW.id;
    ELSIF TG_OP = 'DELETE' THEN
        v_project := OLD.project_id;
        v_user := OLD.user_id;
    ELSE
        v_project := NEW.project_id;
        v_user := NEW.user_id;
    END IF;
    -- An update of the project holds it already, and so should everyone else.
    IF TG_TABLE_NAME <> 'projects' THEN
        PERFORM 1 FROM projects WHERE id = v_project FOR NO KEY UPDATE;
    END IF;
    -- Whoever opens a space then tells its owner, for which this locks the
    -- place too: all at once, in the order of the persons.
    SELECT array_agg(user_id) FILTER (WHERE theirs), array_agg(area) FILTER (WHERE theirs),
           array_agg(project_id) FILTER (WHERE theirs) INTO v_users, v_areas, v_projects
      FROM (SELECT user_id, area, project_id, v_user IS NULL OR user_id = v_user AS theirs FROM notification_areas
             WHERE project_id = v_project
               AND (v_user IS NULL OR user_id = v_user OR (TG_TABLE_NAME = 'space_access' AND area = 'notices'))
             ORDER BY user_id, area FOR UPDATE) a;
    IF v_users IS NULL THEN
        RETURN NULL;
    END IF;
    -- Marked, except for those that are held and cannot be opened. For many
    -- people that takes too long here, and each of them finds it out soon.
    IF cardinality(v_users) <= 100 THEN
        SELECT array_agg(user_id), array_agg(area) INTO v_held_users, v_held_areas
          FROM notification_areas_hold(v_users, v_areas, v_projects);
    END IF;
    UPDATE notification_areas a SET shown = o.open, unread = o.open
      FROM (SELECT x.user_id, x.area, h.user_id IS NULL OR notification_area_open(x.user_id, x.area, v_project) AS open
              FROM unnest(v_users, v_areas) AS x(user_id, area)
         LEFT JOIN unnest(v_held_users, v_held_areas) AS h(user_id, area) USING (user_id, area)) o
     WHERE a.project_id = v_project AND a.user_id = o.user_id AND a.area = o.area
       AND (a.shown, a.unread) IS DISTINCT FROM (o.open, o.open);
    RETURN NULL;
END
$$;
CREATE TRIGGER notification_areas_expect
    AFTER UPDATE OF kind, visibility, owner_id, tickets_enabled, pages_enabled ON projects FOR EACH ROW
    WHEN ((OLD.kind, OLD.visibility, OLD.owner_id, OLD.tickets_enabled, OLD.pages_enabled)
          IS DISTINCT FROM (NEW.kind, NEW.visibility, NEW.owner_id, NEW.tickets_enabled, NEW.pages_enabled))
    EXECUTE FUNCTION notification_areas_expect();
CREATE TRIGGER notification_areas_expect AFTER UPDATE OF is_admin, is_active ON users FOR EACH ROW
    WHEN ((NEW.is_admin AND NOT OLD.is_admin) OR (NEW.is_active AND NOT OLD.is_active))
    EXECUTE FUNCTION notification_areas_expect();
CREATE TRIGGER notification_areas_expect AFTER UPDATE ON instance_settings FOR EACH ROW
    WHEN (OLD.settings -> 'personal_spaces_enabled' IS DISTINCT FROM NEW.settings -> 'personal_spaces_enabled')
    EXECUTE FUNCTION notification_areas_expect();
CREATE TRIGGER notification_areas_expect AFTER INSERT OR UPDATE OR DELETE ON project_members FOR EACH ROW
    EXECUTE FUNCTION notification_areas_expect();
CREATE TRIGGER notification_areas_expect AFTER INSERT OR UPDATE ON space_access FOR EACH ROW
    WHEN (NEW.user_id IS NOT NULL) EXECUTE FUNCTION notification_areas_expect();

-- The pages that are there again, and those in another project now: the entries
-- about them go along, and so does their place in an entry of many.
CREATE FUNCTION notifications_follow_pages() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    v_pages uuid[];
    v_projects uuid[];
    v_before uuid[];
    v_moved boolean[];
    v_project uuid;
    v_left uuid[];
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
    PERFORM 1 FROM notifications WHERE id IN (
            SELECT id FROM notifications WHERE page_id = ANY (v_pages)
            UNION ALL
            SELECT e.id FROM notification_pages m
              JOIN notifications n ON n.bundle = m.bundle
              JOIN notifications e ON e.user_id = n.user_id AND e.actor_id = n.actor_id AND e.bundle IS NOT NULL
                                  AND (e.id = n.id OR (e.read_at IS NULL AND e.project_id = ANY (v_projects)))
             WHERE m.page_id = ANY (v_pages))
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
             WHERE m.page_id = ANY (v_pages) AND n.project_id <> v_project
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
CREATE TRIGGER notifications_follow_pages AFTER UPDATE ON pages
    REFERENCING OLD TABLE AS replaced NEW TABLE AS written
    FOR EACH STATEMENT EXECUTE FUNCTION notifications_follow_pages();

-- Background jobs take turns by who caused them and by kind (`coord::jobs`).
-- Not `created_by`, which administrators and the person can read.
ALTER TABLE jobs
    -- All zeros: the server itself.
    ADD COLUMN caused_by uuid NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000',
    ADD COLUMN claimed_at timestamptz;
DROP INDEX jobs_claim_idx;
CREATE INDEX jobs_turn_idx ON jobs (caused_by, kind, run_at) WHERE status = 'queued';
CREATE INDEX jobs_claimed_idx ON jobs (caused_by, kind, claimed_at) WHERE claimed_at IS NOT NULL;
