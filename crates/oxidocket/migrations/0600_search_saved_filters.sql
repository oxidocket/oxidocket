-- Search: saved filters (named OQL queries) and per-user stars.
-- Owned by the search team (0600-0699).

CREATE TABLE saved_filters (
    id                  uuid PRIMARY KEY,
    owner_id            uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name                text NOT NULL,
    description         text NOT NULL DEFAULT '',
    oql                 text NOT NULL,
    -- private: the owner only; project: everyone who can see project_id;
    -- public: every signed-in user.
    visibility          text NOT NULL DEFAULT 'private'
                        CHECK (visibility IN ('private', 'project', 'public')),
    -- Set only for 'project'. If the project is deleted the filter stays
    -- with its owner (visible to nobody else) rather than being lost.
    project_id          uuid REFERENCES projects (id) ON DELETE SET NULL,
    -- Whether the OQL still parses and compiles, as of validated_at
    -- (checked on save and whenever the filter runs).
    valid               boolean NOT NULL DEFAULT true,
    validation_error    jsonb,
    validated_at        timestamptz NOT NULL DEFAULT now(),
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CHECK (visibility = 'project' OR project_id IS NULL)
);
CREATE UNIQUE INDEX saved_filters_owner_name_key ON saved_filters (owner_id, lower(name));
CREATE INDEX saved_filters_project_idx ON saved_filters (project_id) WHERE project_id IS NOT NULL;
CREATE INDEX saved_filters_public_idx ON saved_filters (lower(name), id) WHERE visibility = 'public';

CREATE TABLE saved_filter_stars (
    user_id             uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    filter_id           uuid NOT NULL REFERENCES saved_filters (id) ON DELETE CASCADE,
    starred_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, filter_id)
);
CREATE INDEX saved_filter_stars_filter_idx ON saved_filter_stars (filter_id);

-- Search orders across projects: newest / most recently updated first (with
-- the id tie-breaker of keyset pagination) can then read just one page.
CREATE INDEX issues_search_created_idx ON issues (created_at DESC, id);
CREATE INDEX issues_search_updated_idx ON issues (updated_at DESC, id);
