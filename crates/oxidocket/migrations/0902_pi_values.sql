-- Personal information found in free text (issue descriptions, comments, ...),
-- sealed by the application and referenced from the text (`crate::pi`).
-- The text itself holds only an opaque reference; the value lives here.

CREATE TABLE pi_values (
    id              uuid PRIMARY KEY,
    -- The detector that found it (`email`); the schema is the same for every kind.
    kind            text NOT NULL,
    -- The row and column whose text points here. The owner is text, not a
    -- foreign key: it can be any table (history rows have a numeric id).
    owner_table     text NOT NULL,
    owner_id        text NOT NULL,
    owner_column    text NOT NULL,
    -- The original spelling, sealed (associated data: id, kind and owner).
    value_ct        bytea NOT NULL,
    -- Keyed blind index of the normalised value: exact search, erasure.
    value_bidx      bytea NOT NULL,
    -- The indexes of the other values it is also known by, if any (an address
    -- glued to the next word is also found, erased and searched as the address).
    value_aliases   bytea[],
    -- The project the owner belongs to, for access checks and erasure reports.
    -- Deferred: a project's own description is written before the project row.
    project_id      uuid REFERENCES projects (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX pi_values_owner_idx ON pi_values (owner_table, owner_id, owner_column);
CREATE INDEX pi_values_bidx_idx ON pi_values (value_bidx);
CREATE INDEX pi_values_aliases_idx ON pi_values USING gin (value_aliases) WHERE value_aliases IS NOT NULL;
CREATE INDEX pi_values_project_idx ON pi_values (project_id) WHERE project_id IS NOT NULL;

COMMENT ON TABLE pi_values IS
    'Sealed personal values found in free text. value_ct is XChaCha20-Poly1305; value_bidx is an HMAC of the normalised value.';

-- Deleting an owner deletes its values, whichever way the row goes (an API
-- call, a cascade from its project or issue, SQL). One statement-level
-- trigger per owner table, so a cascade over a million rows is one delete.
CREATE FUNCTION pi_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM pi_values v
          USING deleted d
          WHERE v.owner_table = TG_TABLE_NAME AND v.owner_id = d.id::text;
    RETURN NULL;
END
$$;

-- These tables belong to other migration ranges; the triggers are created
-- here, after the function exists, rather than in each range's own file
-- (which would run before it).
CREATE TRIGGER pi_owned_delete AFTER DELETE ON issues
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON comments
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON issue_history
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON projects
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON sprints
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON saved_filters
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON boards
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
CREATE TRIGGER pi_owned_delete AFTER DELETE ON api_tokens
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();
