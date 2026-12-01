-- Work tracking, round 2:
-- 1. Ranks become fixed-width base-36 strings (see src/work/rank.rs) that sort
--    with plain string comparison; numeric ranks grew without bound.
-- 2. One definition of "the role a user has in a project" (project_role_of).
-- 3. Search and keyset indexes.

-- 1. Ranks ------------------------------------------------------------------
DROP FUNCTION rank_between(numeric, numeric);

CREATE FUNCTION pg_temp.rank_text(n numeric) RETURNS text LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    digits text := '0123456789abcdefghijklmnopqrstuvwxyz';
    result text := '';
    v numeric := n;
BEGIN
    FOR i IN 1..12 LOOP
        result := substr(digits, mod(v, 36)::int + 1, 1) || result;
        v := div(v, 36);
    END LOOP;
    RETURN result;
END
$$;

ALTER TABLE issues ADD COLUMN new_rank text COLLATE "C";
-- Evenly spread each project's existing order over the rank space (36^12).
UPDATE issues i
   SET new_rank = pg_temp.rank_text(r.rn * div(4738381338321616896::numeric, r.cnt + 1))
  FROM (SELECT id,
               row_number() OVER (PARTITION BY project_id ORDER BY rank, id) AS rn,
               count(*) OVER (PARTITION BY project_id) AS cnt
          FROM issues) r
 WHERE r.id = i.id;
ALTER TABLE issues DROP COLUMN rank;  -- also drops UNIQUE (project_id, rank)
ALTER TABLE issues RENAME COLUMN new_rank TO rank;
ALTER TABLE issues ALTER COLUMN rank SET NOT NULL;
ALTER TABLE issues ADD CONSTRAINT issues_rank_format CHECK (rank ~ '^[0-9a-z]{12}$');
-- Deferrable so a rebalance can renumber a whole project in one statement.
ALTER TABLE issues ADD CONSTRAINT issues_rank_key UNIQUE (project_id, rank)
    DEFERRABLE INITIALLY IMMEDIATE;

-- 2. Access -----------------------------------------------------------------
-- 'admin' | 'member' | 'viewer' | NULL (cannot see). System administrators are
-- admins everywhere; internal projects grant 'viewer' to every active user.
CREATE FUNCTION project_role_of(p_user uuid, p_project uuid) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN u.is_admin THEN 'admin'
                ELSE COALESCE(m.role, CASE WHEN p.visibility = 'internal' THEN 'viewer' END)
           END
      FROM projects p
      JOIN users u ON u.id = p_user AND u.is_active
 LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = p_user
     WHERE p.id = p_project
$$;

-- 3. Indexes ----------------------------------------------------------------
-- Match ORDER BY created_at DESC, id DESC (and updated_at) exactly.
DROP INDEX issues_created_idx;
DROP INDEX issues_updated_idx;
CREATE INDEX issues_created_idx ON issues (project_id, created_at DESC, id DESC);
CREATE INDEX issues_updated_idx ON issues (project_id, updated_at DESC, id DESC);

-- Trigram indexes make `q` (ILIKE '%text%') searches indexable. pg_trgm is a
-- trusted extension (any role with CREATE on the database may install it),
-- but some managed services restrict extensions: without it search still
-- works, just without the index.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_available_extensions WHERE name = 'pg_trgm') THEN
        CREATE EXTENSION IF NOT EXISTS pg_trgm;
        CREATE INDEX issues_summary_trgm_idx ON issues USING gin (summary gin_trgm_ops);
        CREATE INDEX issues_description_trgm_idx ON issues USING gin (description gin_trgm_ops);
    ELSE
        RAISE NOTICE 'pg_trgm is not available; issue text search will not be indexed';
    END IF;
EXCEPTION WHEN insufficient_privilege THEN
    RAISE NOTICE 'not allowed to create pg_trgm; issue text search will not be indexed';
END
$$;
