-- Pages and their versions refer to attachments (0903). A version goes with
-- its page, when old ones are pruned, and from the trash; the references go
-- along, in one statement however many there are.
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON pages
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
CREATE TRIGGER attachment_refs_owned_delete AFTER DELETE ON page_versions
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION attachment_refs_delete_owned();
