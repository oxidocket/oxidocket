-- A filter's name is stored tokenised (`crate::pi`: an address in it becomes a
-- reference), so uniqueness and ordering cannot look at the stored text:
--   name_bidx: keyed hash of lower(name), unique per owner (the address is
--              part of the name that must be unique). Never null: a row that
--              predates the column gets a random value that nothing can
--              match (nothing is deployed yet whose names need migrating);
--   name_sort: lower(name) with addresses redacted, the order of lists and
--              what a page cursor holds (never a reference).
ALTER TABLE saved_filters ADD COLUMN name_bidx bytea NOT NULL
    DEFAULT decode(replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', ''), 'hex');
ALTER TABLE saved_filters ALTER COLUMN name_bidx DROP DEFAULT;
ALTER TABLE saved_filters ADD COLUMN name_sort text NOT NULL DEFAULT '';

DROP INDEX saved_filters_owner_name_key;
DROP INDEX saved_filters_public_idx;
CREATE UNIQUE INDEX saved_filters_owner_name_key ON saved_filters (owner_id, name_bidx);
CREATE INDEX saved_filters_public_idx ON saved_filters (name_sort, id) WHERE visibility = 'public';
