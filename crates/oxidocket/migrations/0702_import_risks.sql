-- The high risks in the last dry run of an upload, as hashes. An apply that does
-- not say which plan was reviewed is refused if there is another one by then.
ALTER TABLE portability_archives ADD COLUMN seen_risks text[] NOT NULL DEFAULT '{}';
