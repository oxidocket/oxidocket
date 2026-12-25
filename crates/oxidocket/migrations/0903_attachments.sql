-- Attachments: files that issue descriptions, comments and pages show or link
-- to. Content is a row plus sealed 1 MiB chunks, like archives (0700).

CREATE TABLE attachments (
    id              uuid PRIMARY KEY,
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    uploaded_by     uuid REFERENCES users (id) ON DELETE SET NULL,
    name_ct         bytea NOT NULL,
    -- Found from the content, never from the name or a header.
    media_type      text NOT NULL,
    -- While uploading: the space reserved for it.
    size_bytes      bigint NOT NULL CHECK (size_bytes >= 0),
    sha256          text NOT NULL DEFAULT '',
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- Whether a text ever referred to it. Only files that no text ever did
    -- count against their uploader: someone else's edit must not.
    was_used        boolean NOT NULL DEFAULT false,
    -- Since when nothing refers to it. The cleanup job keeps it up to date.
    unused_since    timestamptz DEFAULT now(),
    state           text NOT NULL DEFAULT 'uploading' CHECK (state IN ('uploading', 'ready'))
);
CREATE INDEX attachments_project_idx ON attachments (project_id, uploaded_by);
CREATE INDEX attachments_uploading_idx ON attachments (uploaded_by) WHERE state = 'uploading';
CREATE INDEX attachments_unused_idx ON attachments (unused_since) WHERE unused_since IS NOT NULL;

CREATE TABLE attachment_chunks (
    attachment_id   uuid NOT NULL REFERENCES attachments (id) ON DELETE CASCADE,
    seq             int NOT NULL CHECK (seq >= 0),
    data            bytea NOT NULL,
    PRIMARY KEY (attachment_id, seq)
);
-- Sealed bytes do not compress: do not try.
ALTER TABLE attachment_chunks ALTER COLUMN data SET STORAGE EXTERNAL;

-- What refers to an attachment. The owner can be in any table, so it is no
-- foreign key: each owner table needs the trigger below.
CREATE TABLE attachment_refs (
    attachment_id   uuid NOT NULL REFERENCES attachments (id) ON DELETE CASCADE,
    owner_table     text NOT NULL,
    owner_id        uuid NOT NULL,
    PRIMARY KEY (attachment_id, owner_table, owner_id)
);
CREATE INDEX attachment_refs_owner_idx ON attachment_refs (owner_table, owner_id);

-- Whoever removes or adds references locks the files first. So once a deletion
-- has a file, nobody else holds a reference to it, and it never waits for one.
-- The ids are in an array, not joined to `deleted`: PostgreSQL knows nothing
-- about the size of a transition table, and compares each of thousands of
-- references with each of thousands of rows.
CREATE FUNCTION attachment_refs_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    ids uuid[] := ARRAY(SELECT id FROM deleted);
BEGIN
    PERFORM 1 FROM attachments
      WHERE id IN (SELECT attachment_id FROM attachment_refs
                    WHERE owner_table = TG_TABLE_NAME::text AND owner_id = ANY(ids))
      ORDER BY id FOR KEY SHARE;
    DELETE FROM attachment_refs WHERE owner_table = TG_TABLE_NAME::text AND owner_id = ANY(ids);
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON issues
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON comments
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();

-- A project's files go with it, by id: the order in which texts lock them.
CREATE FUNCTION attachments_lock_of_project() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM 1 FROM attachments WHERE project_id = OLD.id ORDER BY id FOR UPDATE;
    RETURN OLD;
END
$$;
CREATE TRIGGER attachments_lock BEFORE DELETE ON projects
    FOR EACH ROW EXECUTE FUNCTION attachments_lock_of_project();

-- The space each project uses, uploads in progress included. Kept by a
-- trigger, so it is right whatever adds or removes files. Adding a file locks
-- the project's row here, which makes the quota hold for parallel uploads.
--
-- Copy this shape for other counters of a project: whoever has a counter must
-- never wait for the project, because an edit of the project (FOR UPDATE) can
-- be waited for by someone who has a file whose deletion waits for the counter.
-- So `project_id` is NOT a foreign key. PostgreSQL checks a foreign key again,
-- and locks the project for that, each time a transaction updates a row that
-- it wrote itself, even if the key stays the same. A trigger that runs once for
-- each file does that as soon as a transaction touches two files. (The same goes
-- for `attachments`: a transaction must not update the same file twice, unless
-- it has the project already.)
-- The project is locked before, by the foreign key of `attachments`: triggers
-- of one event run in the order of their names, and PostgreSQL's (`RI_...`)
-- come before lower-case ones.
CREATE TABLE attachment_usage (
    project_id      uuid PRIMARY KEY,
    files           bigint NOT NULL,
    bytes           bigint NOT NULL
);
CREATE FUNCTION attachment_usage_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE attachment_usage SET files = files - 1, bytes = bytes - OLD.size_bytes
         WHERE project_id = OLD.project_id;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        INSERT INTO attachment_usage AS u (project_id, files, bytes)
             VALUES (NEW.project_id, 1, NEW.size_bytes)
        ON CONFLICT (project_id) DO UPDATE
                SET files = u.files + 1, bytes = u.bytes + EXCLUDED.bytes;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_usage_update AFTER INSERT OR DELETE OR UPDATE OF project_id, size_bytes ON attachments
    FOR EACH ROW EXECUTE FUNCTION attachment_usage_update();
-- In place of the foreign key's cascade.
CREATE FUNCTION attachment_usage_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM attachment_usage WHERE project_id = OLD.id;
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_usage_delete AFTER DELETE ON projects
    FOR EACH ROW EXECUTE FUNCTION attachment_usage_delete();
