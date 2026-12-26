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
    );

-- The rule for personal spaces (1003), which can now be asked without the hour
-- that an administrator has in a space they opened: that is for the person, not
-- for the tools that act for them.
DROP FUNCTION space_role_of(uuid, uuid);
CREATE FUNCTION space_role_of(p_user uuid, p_space uuid, p_in_person boolean DEFAULT true)
RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE
    role text;
BEGIN
    SELECT CASE
           WHEN p.owner_id = u.id THEN
                CASE WHEN personal_spaces_on() THEN 'admin' ELSE 'viewer' END
           WHEN NOT personal_spaces_on() THEN NULL
           WHEN p_in_person AND u.is_admin AND EXISTS (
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
     WHERE p.id = p_space AND p.kind = 'personal';
    RETURN role;
END
$$;
