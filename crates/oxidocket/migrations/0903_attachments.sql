-- Attachments: files that issue descriptions, comments and pages show or link
-- to. Content is a row plus sealed 1 MiB chunks, like archives (0700).

-- The bytes of a file. Files in different projects can share them: that is
-- how a file is copied (see `attachments::moves`). They go with the last one.
CREATE TABLE attachment_contents (
    id              uuid PRIMARY KEY
);

CREATE TABLE attachments (
    id              uuid PRIMARY KEY,
    content_id      uuid NOT NULL REFERENCES attachment_contents (id),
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
CREATE INDEX attachments_content_idx ON attachments (content_id);
CREATE INDEX attachments_uploading_idx ON attachments (uploaded_by) WHERE state = 'uploading';
CREATE INDEX attachments_unused_idx ON attachments (unused_since) WHERE unused_since IS NOT NULL;

CREATE TABLE attachment_chunks (
    content_id      uuid NOT NULL REFERENCES attachment_contents (id) ON DELETE CASCADE,
    seq             int NOT NULL CHECK (seq >= 0),
    data            bytea NOT NULL,
    PRIMARY KEY (content_id, seq)
);
-- Sealed bytes do not compress: do not try.
ALTER TABLE attachment_chunks ALTER COLUMN data SET STORAGE EXTERNAL;

-- The content of deleted files, unless another file has it. Two files with the
-- same content can go at the same moment: each waits for the content first and
-- looks for the other then. This trigger runs before the one that counts the
-- space (by name), so contents are locked before `attachment_usage`.
CREATE FUNCTION attachment_contents_delete() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    ids uuid[] := ARRAY(SELECT DISTINCT content_id FROM deleted);
BEGIN
    PERFORM 1 FROM attachment_contents WHERE id = ANY(ids) ORDER BY id FOR UPDATE;
    DELETE FROM attachment_contents c
     WHERE id = ANY(ids) AND NOT EXISTS (SELECT 1 FROM attachments WHERE content_id = c.id);
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_contents_delete AFTER DELETE ON attachments
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_contents_delete();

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
-- The name of the table is in a variable: `TG_TABLE_NAME` itself has another
-- collation than the index, which PostgreSQL then cannot use.
-- The ids are in an array, not joined to `deleted`: PostgreSQL knows nothing
-- about the size of a transition table, and compares each of thousands of
-- references with each of thousands of rows.
CREATE FUNCTION attachment_refs_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids uuid[] := ARRAY(SELECT id FROM deleted);
BEGIN
    PERFORM 1 FROM attachments
      WHERE id IN (SELECT attachment_id FROM attachment_refs
                    WHERE owner_table = owner AND owner_id = ANY(ids))
      ORDER BY id FOR KEY SHARE;
    DELETE FROM attachment_refs WHERE owner_table = owner AND owner_id = ANY(ids);
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON issues
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON comments
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();

-- An issue goes with its comments, whose references are released first. So the
-- files of all of them are locked before, at once and by id: someone who locks
-- several files (a page that moves) must never meet the deletion halfway. The
-- comments are locked first, so that none gets another reference meanwhile.
-- Each lookup has its own index: with an OR over both, PostgreSQL reads the
-- references of all texts there are.
CREATE FUNCTION attachments_lock_of_issue() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    of_comments uuid[];
    files uuid[];
BEGIN
    PERFORM 1 FROM comments WHERE issue_id = OLD.id ORDER BY id FOR UPDATE;
    of_comments := ARRAY(SELECT id FROM comments WHERE issue_id = OLD.id);
    files := ARRAY(
        SELECT attachment_id FROM attachment_refs WHERE owner_table = 'issues' AND owner_id = OLD.id
        UNION SELECT attachment_id FROM attachment_refs
               WHERE owner_table = 'comments' AND owner_id = ANY(of_comments));
    PERFORM 1 FROM attachments WHERE id = ANY(files) ORDER BY id FOR KEY SHARE;
    RETURN OLD;
END
$$;
CREATE TRIGGER attachments_lock BEFORE DELETE ON issues
    FOR EACH ROW EXECUTE FUNCTION attachments_lock_of_issue();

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
-- it wrote itself, even if the key stays the same. (The same goes for
-- `attachments`: a transaction must not update the same file twice, unless it
-- has the project already.)
-- The project is locked before, by the foreign key of `attachments`: it is
-- checked for each row, and triggers for a statement come after those.
--
-- A large move or deletion changes each counter once, and those of two
-- projects in the order of their ids. An update that changes neither the
-- project nor the size leaves them alone.
CREATE TABLE attachment_usage (
    project_id      uuid PRIMARY KEY,
    files           bigint NOT NULL,
    bytes           bigint NOT NULL
);
CREATE FUNCTION attachment_usage_update() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    c record;
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO attachment_usage AS u (project_id, files, bytes)
             SELECT project_id, count(*), sum(size_bytes)::bigint FROM added
              GROUP BY project_id ORDER BY project_id
        ON CONFLICT (project_id) DO UPDATE
                SET files = u.files + EXCLUDED.files, bytes = u.bytes + EXCLUDED.bytes;
    ELSIF TG_OP = 'UPDATE' THEN
        INSERT INTO attachment_usage AS u (project_id, files, bytes)
             SELECT project_id, sum(n)::bigint, sum(size)::bigint
               FROM (SELECT project_id, 1 AS n, size_bytes AS size FROM added
                     UNION ALL SELECT project_id, -1, -size_bytes FROM removed) c
              GROUP BY project_id HAVING sum(n) <> 0 OR sum(size) <> 0 ORDER BY project_id
        ON CONFLICT (project_id) DO UPDATE
                SET files = u.files + EXCLUDED.files, bytes = u.bytes + EXCLUDED.bytes;
    ELSE
        FOR c IN SELECT project_id, count(*) AS files, sum(size_bytes)::bigint AS bytes
                   FROM removed GROUP BY project_id ORDER BY project_id LOOP
            -- No insert: a deleted project has no counter any more.
            UPDATE attachment_usage SET files = files - c.files, bytes = bytes - c.bytes
             WHERE project_id = c.project_id;
        END LOOP;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_usage_added AFTER INSERT ON attachments
    REFERENCING NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION attachment_usage_update();
CREATE TRIGGER attachment_usage_changed AFTER UPDATE ON attachments
    REFERENCING OLD TABLE AS removed NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION attachment_usage_update();
CREATE TRIGGER attachment_usage_removed AFTER DELETE ON attachments
    REFERENCING OLD TABLE AS removed FOR EACH STATEMENT EXECUTE FUNCTION attachment_usage_update();
-- In place of the foreign key's cascade.
CREATE FUNCTION attachment_usage_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM attachment_usage WHERE project_id = OLD.id;
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_usage_delete AFTER DELETE ON projects
    FOR EACH ROW EXECUTE FUNCTION attachment_usage_delete();
