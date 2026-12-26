-- The archive that someone made of their own personal space.
ALTER TABLE portability_archives
    DROP CONSTRAINT portability_archives_scope_check,
    ADD CONSTRAINT portability_archives_scope_check CHECK (scope IN ('project', 'space', 'instance'));
