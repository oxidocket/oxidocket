-- What people can read without signing on: the issues of a project, its pages, or
-- both. Its admins choose, once an administrator allows it for the instance.
ALTER TABLE projects
    ADD COLUMN tickets_public boolean NOT NULL DEFAULT false,
    ADD COLUMN pages_public   boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT projects_a_space_is_not_public
        CHECK (kind = 'team' OR NOT (tickets_public OR pages_public));

-- Off unless the setting is `true`: a value that is no boolean means the default.
CREATE FUNCTION public_access_on() RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM instance_settings
                    WHERE settings -> 'public_access_enabled' = 'true'::jsonb)
$$;

-- The one place that says what is public now. This is no role: `project_role_of`
-- and all that asks it (searches, events, notifications) know nothing of it.
CREATE FUNCTION tickets_are_public(p_project uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM projects
                    WHERE id = p_project AND kind = 'team' AND tickets_enabled AND tickets_public)
           AND public_access_on()
$$;

CREATE FUNCTION pages_are_public(p_project uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM projects
                    WHERE id = p_project AND kind = 'team' AND pages_enabled AND pages_public)
           AND public_access_on()
$$;
