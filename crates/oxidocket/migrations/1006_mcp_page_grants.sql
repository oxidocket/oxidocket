-- MCP grants for pages and personal spaces. As in 0108: a closed list, and
-- keys that exist have none of the new ones.
SET LOCAL lock_timeout = '3s';

ALTER TABLE api_tokens
    DROP CONSTRAINT api_tokens_mcp_grants_known,
    ADD CONSTRAINT api_tokens_mcp_grants_known CHECK (
        mcp_grants <@ ARRAY['issues.search', 'issues.read', 'issues.create',
                            'issues.update', 'issues.delete', 'users.find',
                            'pages.search', 'pages.read', 'pages.create',
                            'pages.update', 'pages.delete', 'spaces.include']::text[]
    ),
    -- What a change returns shows the page: its title, its place, who wrote it.
    -- And nobody should delete what they cannot read.
    ADD CONSTRAINT api_tokens_mcp_grants_need_reading CHECK (
        NOT mcp_grants && ARRAY['pages.update', 'pages.delete']
        OR mcp_grants @> ARRAY['pages.read']
    );

-- How far a caller reaches into personal spaces. Someone who is signed on is
-- there 'in_person'. A token acts for them: as 'token' if it includes personal
-- spaces, else as 'none', and then there are none for it. Only in person does an
-- administrator have the hour in a space that they opened. There is no default,
-- so a query cannot forget to say who asks; for what someone may see at all,
-- such as whom to notify, it is 'in_person'.
CREATE FUNCTION space_role_of(p_user uuid, p_space uuid, p_reach text)
RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE
    role text;
BEGIN
    SELECT CASE
           WHEN p.owner_id = u.id THEN
                CASE WHEN personal_spaces_on() THEN 'admin' ELSE 'viewer' END
           WHEN NOT personal_spaces_on() THEN NULL
           WHEN p_reach = 'in_person' AND u.is_admin AND EXISTS (
                SELECT 1 FROM space_access a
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
     WHERE p.id = p_space AND p.kind = 'personal' AND p_reach IN ('in_person', 'token');
    RETURN role;
END
$$;

CREATE FUNCTION project_role_of(p_user uuid, p_project uuid, p_reach text)
RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE
    role text;
BEGIN
    SELECT CASE
           WHEN p.kind = 'personal' THEN space_role_of(p_user, p_project, p_reach)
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

CREATE FUNCTION page_role_of(p_user uuid, p_project uuid, p_reach text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT project_role_of(p_user, p.id, p_reach)
      FROM projects p
     WHERE p.id = p_project AND p.pages_enabled
$$;

-- Personal spaces have no tickets.
CREATE OR REPLACE FUNCTION ticket_role_of(p_user uuid, p_project uuid) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT project_role_of(p_user, p.id, 'none')
      FROM projects p
     WHERE p.id = p_project AND p.tickets_enabled
$$;

CREATE FUNCTION spaces_seen_by(p_user uuid, p_reach text) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
    -- MATERIALIZED, or the role would be asked for before the rest is known.
    WITH s AS MATERIALIZED (
        SELECT id FROM projects WHERE kind = 'personal' AND owner_id = p_user
        UNION SELECT id FROM projects WHERE kind = 'personal' AND visibility = 'internal'
        UNION SELECT p.id FROM project_members m
                JOIN projects p ON p.id = m.project_id AND p.kind = 'personal'
               WHERE m.user_id = p_user
        UNION SELECT project_id FROM space_access
               WHERE user_id = p_user AND expires_at > statement_timestamp())
    SELECT s.id FROM s WHERE project_role_of(p_user, s.id, p_reach) IS NOT NULL
$$;

-- Whether a request may read an area of a project: as `notification_area_open`,
-- as far as the caller reaches (see `space_role_of`). Only for what a request
-- reads or marks (`notifications::look`), never to decide what is left out of
-- `notification_areas`: a token would hide entries from its person.
CREATE FUNCTION notification_area_open(p_user uuid, p_area text, p_project uuid, p_reach text) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE p_area WHEN 'tickets' THEN ticket_role_of(p_user, p_project) IS NOT NULL
                       WHEN 'pages' THEN page_role_of(p_user, p_project, p_reach) IS NOT NULL
                       -- The notices are about personal spaces.
                       ELSE p_reach IN ('in_person', 'token') END
$$;

-- What the person can open. For the triggers of 1005 and `notifications::settle`.
CREATE OR REPLACE FUNCTION notification_area_open(p_user uuid, p_area text, p_project uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT notification_area_open(p_user, p_area, p_project, 'in_person')
$$;

DROP FUNCTION spaces_seen_by(uuid);
DROP FUNCTION page_role_of(uuid, uuid);
DROP FUNCTION project_role_of(uuid, uuid);
DROP FUNCTION space_role_of(uuid, uuid);
