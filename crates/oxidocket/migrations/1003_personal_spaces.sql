-- Personal spaces: a project of pages that belongs to one person, and the
-- names it is found by (`/u/<name>`).

-- 1. Projects ---------------------------------------------------------------
ALTER TABLE projects DROP CONSTRAINT projects_key_check;
ALTER TABLE projects
    ADD COLUMN kind     text NOT NULL DEFAULT 'team' CHECK (kind IN ('team', 'personal')),
    -- Whose space it is. NULL once that person is deleted.
    ADD COLUMN owner_id uuid REFERENCES users (id) ON DELETE SET NULL,
    ADD CONSTRAINT projects_only_a_space_has_an_owner CHECK (kind = 'personal' OR owner_id IS NULL),
    ADD CONSTRAINT projects_a_space_has_pages_only
        CHECK (kind = 'team' OR (pages_enabled AND NOT tickets_enabled AND NOT is_archived)),
    -- The key of a space is internal: random, and in a form that no project
    -- key can have, so neither can stand for the other.
    ADD CONSTRAINT projects_key_check
        CHECK (key ~ CASE kind WHEN 'team' THEN '^[A-Z][A-Z0-9]{1,9}$' ELSE '^~[0-9a-f]{32}$' END);
CREATE UNIQUE INDEX projects_space_owner_key ON projects (owner_id);
CREATE INDEX projects_open_spaces_idx ON projects (id) WHERE kind = 'personal' AND visibility = 'internal';
CREATE INDEX projects_spaces_idx ON projects (id) WHERE kind = 'personal';

-- Since when an account is deactivated without a break: a space can be given
-- away only some days after its owner left. Kept here, however the account is
-- changed, so that a moment of being active starts the time again.
ALTER TABLE users ADD COLUMN deactivated_at timestamptz;
CREATE FUNCTION users_deactivated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.deactivated_at := CASE
        WHEN NEW.is_active THEN NULL
        WHEN TG_OP = 'UPDATE' AND NOT OLD.is_active THEN OLD.deactivated_at
        ELSE now() END;
    RETURN NEW;
END
$$;
CREATE TRIGGER users_deactivated_at BEFORE INSERT OR UPDATE OF is_active ON users
    FOR EACH ROW EXECUTE FUNCTION users_deactivated_at();

-- 2. Administrator access ---------------------------------------------------
-- An administrator opened a space that is not shared with them: for an hour,
-- to read, and its owner was told.
CREATE TABLE space_access (
    id          uuid PRIMARY KEY,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    -- NULL once their account is deleted: the owner keeps the notice.
    user_id     uuid REFERENCES users (id) ON DELETE SET NULL,
    -- Why, in the administrator's words (tokenized).
    reason      text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL
);
CREATE INDEX space_access_user_idx ON space_access (user_id, project_id, expires_at);
CREATE INDEX space_access_project_idx ON space_access (project_id);
CREATE TRIGGER pi_owned_delete AFTER DELETE ON space_access
    REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION pi_delete_owned();

-- 3. Roles ------------------------------------------------------------------
-- On unless switched off. Read leniently, as the application does: a value
-- that is no boolean means the default.
CREATE FUNCTION personal_spaces_on() RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (SELECT 1 FROM instance_settings
                        WHERE settings -> 'personal_spaces_enabled' = 'false'::jsonb)
$$;

-- The role of an active user in a personal space. The first that applies: its
-- owner; nobody else while spaces are switched off; an administrator with access
-- for now; whom it is shared with. Without an active owner it can only be read.
CREATE FUNCTION space_role_of(p_user uuid, p_space uuid) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE
    role text;
BEGIN
    SELECT CASE
           WHEN p.owner_id = u.id THEN
                CASE WHEN personal_spaces_on() THEN 'admin' ELSE 'viewer' END
           WHEN NOT personal_spaces_on() THEN NULL
           WHEN u.is_admin AND EXISTS (SELECT 1 FROM space_access a
                                        WHERE a.user_id = u.id AND a.project_id = p.id
                                          AND a.expires_at > statement_timestamp()) THEN 'viewer'
           WHEN m.role IS NOT NULL
                AND EXISTS (SELECT 1 FROM users o WHERE o.id = p.owner_id AND o.is_active) THEN m.role
           WHEN m.role IS NOT NULL OR p.visibility = 'internal' THEN 'viewer'
           END
      INTO role
      FROM projects p
      JOIN users u ON u.id = p_user AND u.is_active
 LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = p_user
     WHERE p.id = p_space AND p.kind = 'personal';
    RETURN role;
END
$$;

-- 'admin' | 'member' | 'viewer' | NULL (cannot see). In a team project: system
-- administrators are admins, and internal projects grant 'viewer' to every
-- active user. The rule for spaces is in a function of its own, because lists
-- and searches call this one for every project: whatever is in its body costs
-- time for team projects as well. In PL/pgSQL, which keeps the plan: one in SQL
-- is planned again by each call from another function, such as ticket_role_of.
CREATE OR REPLACE FUNCTION project_role_of(p_user uuid, p_project uuid) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE
    role text;
BEGIN
    SELECT CASE
           WHEN p.kind = 'personal' THEN space_role_of(p_user, p_project)
           WHEN u.is_admin THEN 'admin'
           ELSE COALESCE(m.role, CASE WHEN p.visibility = 'internal' THEN 'viewer' END)
           END
      INTO role
      FROM projects p
      JOIN users u ON u.id = p_user AND u.is_active
 LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = p_user
     WHERE p.id = p_project;
    RETURN role;
END
$$;

-- The spaces a person can open, their own included, found without asking for
-- their role in all the others.
CREATE FUNCTION spaces_seen_by(p_user uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
    -- MATERIALIZED, or the role would be asked for before the rest is known.
    WITH s AS MATERIALIZED (
        SELECT id FROM projects WHERE kind = 'personal' AND owner_id = p_user
        UNION SELECT id FROM projects WHERE kind = 'personal' AND visibility = 'internal'
        UNION SELECT p.id FROM project_members m
                JOIN projects p ON p.id = m.project_id AND p.kind = 'personal'
               WHERE m.user_id = p_user
        UNION SELECT project_id FROM space_access
               WHERE user_id = p_user AND expires_at > statement_timestamp())
    SELECT s.id FROM s WHERE project_role_of(p_user, s.id) IS NOT NULL
$$;

-- 4. Names ------------------------------------------------------------------
-- One namespace for usernames and the names of spaces. A row is a name that is
-- in use, by a person (their username), a space, or both when a space is called
-- like its owner; or one that was given up and is held for a while, so that old
-- links and mentions do not lead to somebody else.
CREATE TABLE space_names (
    -- The blind index of the lower-cased name, the same as in
    -- users.username_bidx, so the two can be compared.
    name_bidx   bytea PRIMARY KEY,
    -- The name of the space as typed, sealed for the project's id. NULL for a
    -- name that no space has: usernames are in `users`.
    name_ct     bytea,
    -- Whose username it is. Of a name given up: who may take it back.
    user_id     uuid REFERENCES users (id) ON DELETE SET NULL ON UPDATE CASCADE,
    project_id  uuid REFERENCES projects (id) ON DELETE SET NULL,
    released_at timestamptz,
    CONSTRAINT space_names_in_use CHECK (
        CASE WHEN released_at IS NULL THEN num_nonnulls(user_id, project_id) > 0
             ELSE project_id IS NULL END),
    CONSTRAINT space_names_of_a_space CHECK ((name_ct IS NULL) = (project_id IS NULL)),
    -- Deferred: a new name is taken before the old one is given up, so people
    -- who want each other's names never wait for one another.
    CONSTRAINT space_names_project_key UNIQUE (project_id) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX space_names_user_idx ON space_names (user_id);
CREATE INDEX space_names_released_idx ON space_names (released_at) WHERE released_at IS NOT NULL;

-- How long a name that was given up is held.
CREATE FUNCTION name_hold() RETURNS interval LANGUAGE sql IMMUTABLE AS $$ SELECT interval '90 days' $$;

-- Whether a person may use a name: nobody else uses it, and it is not held for
-- somebody else. (NULL: a person who does not exist yet.)
CREATE FUNCTION name_open_to(n space_names, p_person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT COALESCE(
           CASE WHEN n.released_at IS NOT NULL
                THEN n.released_at <= now() - name_hold() OR n.user_id = p_person
                ELSE (n.user_id IS NULL OR n.user_id = p_person)
                     AND (n.project_id IS NULL
                          OR EXISTS (SELECT 1 FROM projects p
                                      WHERE p.id = n.project_id AND p.owner_id = p_person))
           END, false)
$$;

-- Take a name for a person (their username; no p_space) or for the space of
-- that person. False if they may not have it. One statement, so of two who ask
-- at once one gets it.
CREATE FUNCTION claim_name(p_bidx bytea, p_person uuid, p_space uuid, p_name_ct bytea) RETURNS boolean
LANGUAGE sql AS $$
    WITH claimed AS (
        INSERT INTO space_names AS n (name_bidx, user_id, project_id, name_ct)
             VALUES (p_bidx, CASE WHEN p_space IS NULL THEN p_person END, p_space, p_name_ct)
        ON CONFLICT (name_bidx) DO UPDATE
                SET user_id = COALESCE(EXCLUDED.user_id, CASE WHEN n.released_at IS NULL THEN n.user_id END),
                    project_id = COALESCE(EXCLUDED.project_id, n.project_id),
                    name_ct = COALESCE(EXCLUDED.name_ct, n.name_ct),
                    released_at = NULL
              WHERE name_open_to(n, p_person)
          RETURNING 1)
    SELECT EXISTS (SELECT 1 FROM claimed)
$$;

-- A space keeps no name but p_keep (NULL: none). A name that was only the
-- space's is held for its owner.
CREATE FUNCTION release_space_name(p_space uuid, p_owner uuid, p_keep bytea) RETURNS void
LANGUAGE sql AS $$
    UPDATE space_names
       SET project_id = NULL, name_ct = NULL,
           released_at = CASE WHEN user_id IS NULL THEN now() END,
           user_id = COALESCE(user_id, p_owner)
     WHERE project_id = p_space AND name_bidx IS DISTINCT FROM p_keep
$$;

-- Usernames take part however an account is written: sign-up, an invitation,
-- an administrator, single sign-on, an import, the command line.
CREATE FUNCTION users_claim_name() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND NEW.username_bidx = OLD.username_bidx THEN
        RETURN NULL;
    END IF;
    IF NOT claim_name(NEW.username_bidx, NEW.id, NULL, NULL) THEN
        RAISE unique_violation USING MESSAGE = 'the name is taken',
              TABLE = 'space_names', CONSTRAINT = 'space_names_taken';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        UPDATE space_names
           SET released_at = CASE WHEN project_id IS NULL THEN now() END,
               user_id = CASE WHEN project_id IS NULL THEN user_id END
         WHERE name_bidx = OLD.username_bidx;
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER users_claim_name AFTER INSERT OR UPDATE OF username_bidx ON users
    FOR EACH ROW EXECUTE FUNCTION users_claim_name();

-- The username of someone who is deleted is held too, for nobody.
CREATE FUNCTION users_release_name() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE space_names
       SET released_at = CASE WHEN project_id IS NULL THEN COALESCE(released_at, now()) END,
           user_id = NULL
     WHERE user_id = OLD.id;
    RETURN OLD;
END
$$;
CREATE TRIGGER users_release_name BEFORE DELETE ON users
    FOR EACH ROW EXECUTE FUNCTION users_release_name();

CREATE FUNCTION projects_release_name() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM release_space_name(OLD.id, OLD.owner_id, NULL);
    RETURN OLD;
END
$$;
CREATE TRIGGER projects_release_name BEFORE DELETE ON projects
    FOR EACH ROW WHEN (OLD.kind = 'personal') EXECUTE FUNCTION projects_release_name();

-- 5. Notifications ----------------------------------------------------------
-- About an issue; or about what administrators did to a personal space, for
-- the person who owned it then: one opened it (with the access), or gave it to
-- someone else.
ALTER TABLE notifications DROP CONSTRAINT notifications_reasons_check;
ALTER TABLE notifications
    ALTER COLUMN issue_id DROP NOT NULL,
    ADD COLUMN space_access_id uuid UNIQUE REFERENCES space_access (id) ON DELETE CASCADE,
    ADD CONSTRAINT notifications_about_one_thing CHECK (
        CASE WHEN 'space_opened' = ANY (reasons) THEN space_access_id IS NOT NULL AND issue_id IS NULL
             WHEN 'space_reassigned' = ANY (reasons) THEN num_nonnulls(issue_id, space_access_id) = 0
             ELSE issue_id IS NOT NULL AND space_access_id IS NULL END),
    ADD CONSTRAINT notifications_reasons_check
        CHECK (reasons <@ ARRAY['mentioned', 'assigned', 'commented', 'updated', 'resolved',
                                'space_opened', 'space_reassigned']::text[]
               AND cardinality(reasons) > 0);

-- 6. Audit log --------------------------------------------------------------
-- Whose space an entry is about, at that time. No foreign key: the log keeps
-- the id of an account that is deleted later.
ALTER TABLE audit_log ADD COLUMN space_owner_id uuid;
