-- Pages and their versions refer to attachments (0903). A version goes with
-- its page, when old ones are pruned, and from the trash; the references go
-- along, in one statement however many there are.
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();

-- Files that a page or version names but does not refer to, because they are in
-- another project or its writer could not read them. If the page moves to the
-- project of such a file it can become a reference, without a search through
-- all texts. No foreign key to `attachments`: files of other projects are not
-- locked for this, and the id of a deleted one does no harm.
CREATE TABLE attachment_mentions (
    owner_table     text NOT NULL,
    owner_id        uuid NOT NULL,
    attachment_id   uuid NOT NULL,
    PRIMARY KEY (owner_table, owner_id, attachment_id)
);
CREATE FUNCTION attachment_mentions_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
    ids uuid[] := ARRAY(SELECT id FROM deleted);
BEGIN
    DELETE FROM attachment_mentions WHERE owner_table = owner AND owner_id = ANY(ids);
    RETURN NULL;
END
$$;
CREATE TRIGGER attachment_mentions_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_mentions_delete_owned();
CREATE TRIGGER attachment_mentions_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_mentions_delete_owned();

-- `body` with the ids `old` replaced by those at the same place in `new`,
-- wherever they are and in any case, as attachments::referenced finds them.
-- Used when a page moves to another project with copies of its files.
CREATE FUNCTION attachment_ids_replace(body text, old uuid[], new uuid[]) RETURNS text
LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN
    FOR i IN 1 .. cardinality(old) LOOP
        body := regexp_replace(body, old[i]::text, new[i]::text, 'gi');
    END LOOP;
    RETURN body;
END
$$;
