-- Pages and their versions refer to attachments (0903). A version goes with
-- its page, when old ones are pruned, and from the trash; the references go
-- along, in one statement however many there are.
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();

-- `body` with the ids `old` replaced by those at the same place in `new`,
-- wherever they are and in any case, as attachments::mentioned finds them.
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
