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
CREATE FUNCTION attachment_refs_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM 1 FROM attachments
      WHERE id IN (SELECT r.attachment_id FROM attachment_refs r JOIN deleted d ON r.owner_id = d.id
                    WHERE r.owner_table = TG_TABLE_NAME)
      ORDER BY id FOR KEY SHARE;
    DELETE FROM attachment_refs r
          USING deleted d
          WHERE r.owner_table = TG_TABLE_NAME AND r.owner_id = d.id;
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
-- the project's row, which is what makes the quota hold for parallel uploads.
CREATE TABLE attachment_usage (
    project_id      uuid PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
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
