-- The two areas of a project, tickets and pages. An area that is off is
-- hidden from everyone and kept: nothing is deleted.
ALTER TABLE projects
    ADD COLUMN tickets_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN pages_enabled   boolean NOT NULL DEFAULT true,
    ADD CONSTRAINT projects_an_area_is_on CHECK (tickets_enabled OR pages_enabled);

-- The user's role in a project as far as its tickets (or pages) go: NULL if
-- they cannot see the project, and NULL while that area is off. Who has which
-- role stays the business of `project_role_of`. Every query that shows ticket
-- content of more than one project asks `ticket_role_of`.
CREATE FUNCTION ticket_role_of(p_user uuid, p_project uuid) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT project_role_of(p_user, p.id)
      FROM projects p
     WHERE p.id = p_project AND p.tickets_enabled
$$;

CREATE FUNCTION page_role_of(p_user uuid, p_project uuid) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT project_role_of(p_user, p.id)
      FROM projects p
     WHERE p.id = p_project AND p.pages_enabled
$$;
