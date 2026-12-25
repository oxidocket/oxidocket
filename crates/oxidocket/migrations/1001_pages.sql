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

-- The addresses written in them go with them (see 0902).
CREATE TRIGGER pi_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
