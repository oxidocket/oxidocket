-- Pages: a tree of Markdown documents in a project, and their versions.
CREATE TABLE pages (
    id            uuid PRIMARY KEY,
    -- The id in links: short, never reused, not a secret.
    short_id      text NOT NULL UNIQUE CHECK (short_id ~ '^[2-9a-hjkmnp-z]{8}$'),
    project_id    uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    parent_id     uuid,
    -- The list the page is ranked in, and has a slug of its own in: the
    -- children of its parent, or the top level of its project.
    list_id       uuid NOT NULL GENERATED ALWAYS AS (COALESCE(parent_id, project_id)) STORED,
    title         text NOT NULL,
    slug          text NOT NULL CHECK (slug <> ''),
    -- The author chose the slug, so it no longer follows the title.
    slug_is_custom boolean NOT NULL DEFAULT false,
    body          text NOT NULL,
    rank          text COLLATE "C" NOT NULL,
    version       integer NOT NULL DEFAULT 1 CHECK (version > 0),
    -- What the texts of its versions take. Kept by a trigger.
    versions_bytes bigint NOT NULL DEFAULT 0,
    created_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    updated_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    deleted_at    timestamptz,
    deleted_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    -- The page that was moved to the trash, taking this one along (itself for
    -- that page). Restoring or purging it covers the same pages.
    trash_root_id uuid REFERENCES pages (id),
    UNIQUE (project_id, id),
    -- A parent is always in the same project. A subtree changes projects in
    -- one statement, after which this is checked.
    FOREIGN KEY (project_id, parent_id) REFERENCES pages (project_id, id),
    CHECK (parent_id <> id),
    CHECK ((deleted_at IS NULL) = (trash_root_id IS NULL)),
    -- Trashed pages keep their rank, so a restored one is back in its place.
    CONSTRAINT pages_rank_key UNIQUE (list_id, rank) DEFERRABLE INITIALLY IMMEDIATE
);
CREATE UNIQUE INDEX pages_slug_key ON pages (list_id, slug) WHERE deleted_at IS NULL;
CREATE INDEX pages_parent_idx ON pages (parent_id);
CREATE INDEX pages_trash_root_idx ON pages (trash_root_id) WHERE trash_root_id IS NOT NULL;
CREATE INDEX pages_trash_idx ON pages (project_id, deleted_at DESC, id DESC) WHERE trash_root_id = id;

-- Every saved title and body, the current one included.
CREATE TABLE page_versions (
    id         uuid PRIMARY KEY,
    page_id    uuid NOT NULL REFERENCES pages (id) ON DELETE CASCADE,
    version    integer NOT NULL CHECK (version > 0),
    title      text NOT NULL,
    body       text NOT NULL,
    author_id  uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (page_id, version)
);

-- The space the page texts of each project take, versions and trash included.
-- Kept by triggers, so it is right whatever adds, moves or removes pages. They
-- run once per statement: a large tree is one change of a project's row.
--
-- Whoever changes a page's text, or adds, moves or deletes pages, holds the
-- lock of the project row (of both, for a move), so a row here is only ever
-- locked after it. That also covers the foreign key, which PostgreSQL checks
-- again when a row changes twice in a transaction. Changes without that lock
-- (a user is deleted, and no longer the author) add up to 0 and must not touch
-- this table.
CREATE TABLE page_text_usage (
    project_id uuid PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
    bytes      bigint NOT NULL
);
CREATE FUNCTION page_versions_bytes_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE pages p SET versions_bytes = p.versions_bytes + c.bytes
      FROM (SELECT page_id, (CASE TG_OP WHEN 'INSERT' THEN 1 ELSE -1 END)
                            * sum(octet_length(title) + octet_length(body))::bigint AS bytes
              FROM changed GROUP BY page_id) c
     WHERE p.id = c.page_id;
    RETURN NULL;
END
$$;
CREATE TRIGGER page_versions_added AFTER INSERT ON page_versions
    REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION page_versions_bytes_update();
CREATE TRIGGER page_versions_removed AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION page_versions_bytes_update();

CREATE FUNCTION page_text_usage_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        UPDATE page_text_usage u SET bytes = u.bytes - c.bytes
          FROM (SELECT project_id, sum(versions_bytes + octet_length(title) + octet_length(body))::bigint AS bytes
                  FROM removed GROUP BY project_id) c
         WHERE u.project_id = c.project_id;
    ELSIF TG_OP = 'INSERT' THEN
        INSERT INTO page_text_usage AS u (project_id, bytes)
             SELECT project_id, sum(versions_bytes + octet_length(title) + octet_length(body))::bigint
               FROM added GROUP BY project_id
        ON CONFLICT (project_id) DO UPDATE SET bytes = u.bytes + EXCLUDED.bytes;
    ELSE
        INSERT INTO page_text_usage AS u (project_id, bytes)
             SELECT project_id, sum(bytes)::bigint
               FROM (SELECT project_id, versions_bytes + octet_length(title) + octet_length(body) AS bytes FROM added
                     UNION ALL
                     SELECT project_id, -(versions_bytes + octet_length(title) + octet_length(body)) FROM removed) c
              GROUP BY project_id HAVING sum(bytes) <> 0
        ON CONFLICT (project_id) DO UPDATE SET bytes = u.bytes + EXCLUDED.bytes;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER page_text_added AFTER INSERT ON pages
    REFERENCING NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION page_text_usage_update();
CREATE TRIGGER page_text_changed AFTER UPDATE ON pages
    REFERENCING OLD TABLE AS removed NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION page_text_usage_update();
CREATE TRIGGER page_text_removed AFTER DELETE ON pages
    REFERENCING OLD TABLE AS removed FOR EACH STATEMENT EXECUTE FUNCTION page_text_usage_update();

-- The addresses written in them go with them (see 0902).
CREATE TRIGGER pi_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
