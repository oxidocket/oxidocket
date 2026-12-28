-- A database of the release whose last migration is 0902, before files and pages.
-- That release's own program filled it: `seed_project` of the tests, a mention, an
-- email address in a comment, and an export of the project. Then
-- `pg_dump --inserts --no-owner --no-privileges --no-comments`, without the lines
-- that start with a backslash and the one that sets `search_path`. It is not to be
-- edited.
--
-- PostgreSQL database dump
--


-- Dumped from database version 17.12
-- Dumped by pg_dump version 17.12 (Homebrew)

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Name: pg_trgm; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;


--
-- Name: pi_delete_owned(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.pi_delete_owned() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    DELETE FROM pi_values v
          USING deleted d
          WHERE v.owner_table = TG_TABLE_NAME AND v.owner_id = d.id::text;
    RETURN NULL;
END
$$;


--
-- Name: project_role_of(uuid, uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.project_role_of(p_user uuid, p_project uuid) RETURNS text
    LANGUAGE sql STABLE
    AS $$
    SELECT CASE WHEN u.is_admin THEN 'admin'
                ELSE COALESCE(m.role, CASE WHEN p.visibility = 'internal' THEN 'viewer' END)
           END
      FROM projects p
      JOIN users u ON u.id = p_user AND u.is_active
 LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = p_user
     WHERE p.id = p_project
$$;


SET default_tablespace = '';

SET default_table_access_method = heap;

--
-- Name: _sqlx_migrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public._sqlx_migrations (
    version bigint NOT NULL,
    description text NOT NULL,
    installed_on timestamp with time zone DEFAULT now() NOT NULL,
    success boolean NOT NULL,
    checksum bytea NOT NULL,
    execution_time bigint NOT NULL
);


--
-- Name: api_token_expiry_warnings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.api_token_expiry_warnings (
    token_id uuid NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    warned_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: api_token_warning_emails; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.api_token_warning_emails (
    user_id uuid NOT NULL,
    sent_at timestamp with time zone NOT NULL
);


--
-- Name: api_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.api_tokens (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    name text NOT NULL,
    token_hash bytea NOT NULL,
    token_prefix text NOT NULL,
    scopes text[] DEFAULT '{}'::text[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone,
    expires_at timestamp with time zone,
    revoked_at timestamp with time zone,
    mcp_grants text[] DEFAULT '{}'::text[] NOT NULL,
    CONSTRAINT api_tokens_mcp_grants_known CHECK ((mcp_grants <@ ARRAY['issues.search'::text, 'issues.read'::text, 'issues.create'::text, 'issues.update'::text, 'issues.delete'::text, 'users.find'::text]))
);


--
-- Name: audit_log; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.audit_log (
    id bigint NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    actor_id uuid,
    action text NOT NULL,
    target_type text NOT NULL,
    target_id text NOT NULL,
    project_id uuid,
    data jsonb DEFAULT '{}'::jsonb NOT NULL
);


--
-- Name: audit_log_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.audit_log_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: audit_log_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.audit_log_id_seq OWNED BY public.audit_log.id;


--
-- Name: auth_providers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.auth_providers (
    id uuid NOT NULL,
    kind text NOT NULL,
    name text NOT NULL,
    enabled boolean DEFAULT false NOT NULL,
    "position" integer DEFAULT 0 NOT NULL,
    config jsonb NOT NULL,
    secrets bytea,
    secret_names text[] DEFAULT '{}'::text[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT auth_providers_kind_check CHECK ((kind = ANY (ARRAY['ldap'::text, 'oidc'::text, 'saml'::text]))),
    CONSTRAINT auth_providers_name_check CHECK (((length(name) >= 1) AND (length(name) <= 100)))
);


--
-- Name: auth_settings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.auth_settings (
    singleton boolean DEFAULT true NOT NULL,
    local_login_enabled boolean DEFAULT true NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT auth_settings_singleton_check CHECK (singleton)
);


--
-- Name: board_column_statuses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.board_column_statuses (
    board_id uuid NOT NULL,
    column_id uuid NOT NULL,
    project_id uuid NOT NULL,
    status_id uuid NOT NULL,
    "position" integer DEFAULT 0 NOT NULL
);


--
-- Name: board_columns; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.board_columns (
    id uuid NOT NULL,
    board_id uuid NOT NULL,
    name text NOT NULL,
    "position" integer NOT NULL,
    min_wip integer,
    max_wip integer,
    wip_enforce text DEFAULT 'soft'::text NOT NULL,
    CONSTRAINT board_columns_check CHECK (((min_wip IS NULL) OR (max_wip IS NULL) OR (min_wip <= max_wip))),
    CONSTRAINT board_columns_max_wip_check CHECK ((max_wip >= 1)),
    CONSTRAINT board_columns_min_wip_check CHECK ((min_wip >= 0)),
    CONSTRAINT board_columns_wip_enforce_check CHECK ((wip_enforce = ANY (ARRAY['soft'::text, 'hard'::text])))
);


--
-- Name: board_ranks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.board_ranks (
    board_id uuid NOT NULL,
    issue_id uuid NOT NULL,
    rank text NOT NULL COLLATE pg_catalog."C",
    CONSTRAINT board_ranks_rank_check CHECK ((rank ~ '^[0-9a-z]{12}$'::text))
);


--
-- Name: boards; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.boards (
    id uuid NOT NULL,
    project_id uuid NOT NULL,
    name text NOT NULL,
    kind text NOT NULL,
    filter jsonb,
    filter_oql text,
    swimlanes text DEFAULT 'none'::text NOT NULL,
    ordering text DEFAULT 'project'::text NOT NULL,
    allow_parallel_sprints boolean DEFAULT false NOT NULL,
    hide_done_after_days integer,
    sprint_seq integer DEFAULT 0 NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    sprint_manager_role text DEFAULT 'member'::text NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    CONSTRAINT boards_hide_done_after_days_check CHECK (((hide_done_after_days >= 0) AND (hide_done_after_days <= 3650))),
    CONSTRAINT boards_kind_check CHECK ((kind = ANY (ARRAY['kanban'::text, 'scrum'::text]))),
    CONSTRAINT boards_ordering_check CHECK ((ordering = ANY (ARRAY['project'::text, 'board'::text]))),
    CONSTRAINT boards_sprint_manager_role_check CHECK ((sprint_manager_role = ANY (ARRAY['member'::text, 'admin'::text]))),
    CONSTRAINT boards_swimlanes_check CHECK ((swimlanes = ANY (ARRAY['none'::text, 'assignee'::text, 'parent'::text, 'priority'::text, 'type'::text])))
);


--
-- Name: comments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.comments (
    id uuid NOT NULL,
    issue_id uuid NOT NULL,
    author_id uuid,
    body text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: email_settings_version_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.email_settings_version_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: email_settings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.email_settings (
    id uuid NOT NULL,
    singleton boolean DEFAULT true NOT NULL,
    provider text NOT NULL,
    enabled boolean NOT NULL,
    from_address_ct bytea NOT NULL,
    from_name_ct bytea,
    reply_to_ct bytea,
    config jsonb NOT NULL,
    secrets bytea NOT NULL,
    secret_names text[] NOT NULL,
    version bigint DEFAULT nextval('public.email_settings_version_seq'::regclass) NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_by uuid,
    CONSTRAINT email_settings_provider_check CHECK ((provider = ANY (ARRAY['sendgrid'::text, 'ses'::text]))),
    CONSTRAINT email_settings_singleton_check CHECK (singleton)
);


--
-- Name: instance_key_check; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.instance_key_check (
    id boolean DEFAULT true NOT NULL,
    value bytea NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT instance_key_check_id_check CHECK (id)
);


--
-- Name: instance_settings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.instance_settings (
    id boolean DEFAULT true NOT NULL,
    settings jsonb DEFAULT '{}'::jsonb NOT NULL,
    version bigint DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_by uuid,
    CONSTRAINT instance_settings_id_check CHECK (id)
);


--
-- Name: invitations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.invitations (
    id uuid NOT NULL,
    email_ct bytea NOT NULL,
    email_bidx bytea NOT NULL,
    generation integer DEFAULT 1 NOT NULL,
    token_hash bytea NOT NULL,
    send_job_id uuid,
    invited_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone,
    accepted_at timestamp with time zone,
    accepted_user_id uuid,
    CONSTRAINT invitations_check CHECK (((revoked_at IS NULL) OR (accepted_at IS NULL)))
);


--
-- Name: issue_history; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_history (
    id bigint NOT NULL,
    issue_id uuid NOT NULL,
    actor_id uuid,
    at timestamp with time zone DEFAULT now() NOT NULL,
    field text NOT NULL,
    old_value jsonb,
    new_value jsonb
);


--
-- Name: issue_history_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.issue_history_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: issue_history_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.issue_history_id_seq OWNED BY public.issue_history.id;


--
-- Name: issue_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_links (
    id uuid NOT NULL,
    source_id uuid NOT NULL,
    target_id uuid NOT NULL,
    kind text NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT issue_links_check CHECK ((source_id <> target_id)),
    CONSTRAINT issue_links_kind_check CHECK ((kind = ANY (ARRAY['blocks'::text, 'relates'::text, 'duplicates'::text])))
);


--
-- Name: issue_types; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_types (
    id uuid NOT NULL,
    project_id uuid NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    icon text NOT NULL,
    color text NOT NULL,
    level smallint DEFAULT 0 NOT NULL,
    "position" integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: issue_watchers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_watchers (
    issue_id uuid NOT NULL,
    user_id uuid NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: issues; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issues (
    id uuid NOT NULL,
    project_id uuid NOT NULL,
    number bigint NOT NULL,
    type_id uuid NOT NULL,
    status_id uuid NOT NULL,
    summary text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    priority text DEFAULT 'medium'::text NOT NULL,
    assignee_id uuid,
    reporter_id uuid,
    labels text[] DEFAULT '{}'::text[] NOT NULL,
    due_date date,
    estimate double precision,
    parent_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    resolved_at timestamp with time zone,
    rank text NOT NULL COLLATE pg_catalog."C",
    CONSTRAINT issues_check CHECK (((parent_id IS NULL) OR (parent_id <> id))),
    CONSTRAINT issues_estimate_check CHECK ((estimate >= (0)::double precision)),
    CONSTRAINT issues_priority_check CHECK ((priority = ANY (ARRAY['lowest'::text, 'low'::text, 'medium'::text, 'high'::text, 'highest'::text]))),
    CONSTRAINT issues_rank_format CHECK ((rank ~ '^[0-9a-z]{12}$'::text))
);


--
-- Name: jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.jobs (
    id uuid NOT NULL,
    kind text NOT NULL,
    payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    status text DEFAULT 'queued'::text NOT NULL,
    progress real DEFAULT 0 NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    max_attempts integer DEFAULT 3 NOT NULL,
    run_at timestamp with time zone DEFAULT now() NOT NULL,
    locked_by text,
    locked_until timestamp with time zone,
    last_error text,
    result jsonb,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT jobs_status_check CHECK ((status = ANY (ARRAY['queued'::text, 'running'::text, 'succeeded'::text, 'failed'::text, 'cancelled'::text])))
);


--
-- Name: login_attempts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.login_attempts (
    id bigint NOT NULL,
    kind text NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    ip text,
    key text NOT NULL,
    CONSTRAINT login_attempts_kind_check CHECK ((kind = ANY (ARRAY['login'::text, 'signup'::text, 'password'::text, 'invitation'::text])))
);


--
-- Name: login_attempts_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.login_attempts_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: login_attempts_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.login_attempts_id_seq OWNED BY public.login_attempts.id;


--
-- Name: notification_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.notification_events (
    id uuid NOT NULL,
    processed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: notification_settings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.notification_settings (
    user_id uuid NOT NULL,
    mentioned boolean DEFAULT true NOT NULL,
    assigned boolean DEFAULT true NOT NULL,
    commented boolean DEFAULT true NOT NULL,
    updated boolean DEFAULT true NOT NULL,
    resolved boolean DEFAULT true NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: notifications; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.notifications (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    issue_id uuid NOT NULL,
    project_id uuid NOT NULL,
    actor_id uuid,
    reasons text[] NOT NULL,
    fields text[] DEFAULT '{}'::text[] NOT NULL,
    comment_id uuid,
    events integer DEFAULT 1 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    read_at timestamp with time zone,
    comments integer DEFAULT 0 NOT NULL,
    CONSTRAINT notifications_reasons_check CHECK (((reasons <@ ARRAY['mentioned'::text, 'assigned'::text, 'commented'::text, 'updated'::text, 'resolved'::text]) AND (cardinality(reasons) > 0)))
);


--
-- Name: oidc_used_states; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oidc_used_states (
    state_hash bytea NOT NULL,
    expires_at timestamp with time zone NOT NULL
);


--
-- Name: pi_value_aliases; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pi_value_aliases (
    alias_bidx bytea NOT NULL,
    value_id uuid NOT NULL
);


--
-- Name: pi_values; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pi_values (
    id uuid NOT NULL,
    kind text NOT NULL,
    owner_table text NOT NULL,
    owner_id text NOT NULL,
    owner_column text NOT NULL,
    value_ct bytea NOT NULL,
    value_bidx bytea NOT NULL,
    project_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: portability_archives; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.portability_archives (
    id uuid NOT NULL,
    kind text NOT NULL,
    scope text NOT NULL,
    source text DEFAULT 'oxidocket'::text NOT NULL,
    project_ids uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    created_by uuid NOT NULL,
    filename text NOT NULL,
    size_bytes bigint DEFAULT 0 NOT NULL,
    sha256 text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    analysis jsonb,
    apply_job_id uuid,
    failure jsonb,
    applied_at timestamp with time zone,
    result jsonb,
    CONSTRAINT portability_archives_kind_check CHECK ((kind = ANY (ARRAY['export'::text, 'upload'::text]))),
    CONSTRAINT portability_archives_scope_check CHECK ((scope = ANY (ARRAY['project'::text, 'instance'::text]))),
    CONSTRAINT portability_archives_source_check CHECK ((source = ANY (ARRAY['oxidocket'::text, 'jira_json'::text, 'jira_csv'::text])))
);


--
-- Name: portability_chunks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.portability_chunks (
    archive_id uuid NOT NULL,
    seq integer NOT NULL,
    data bytea NOT NULL,
    CONSTRAINT portability_chunks_seq_check CHECK ((seq >= 0))
);


--
-- Name: project_members; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.project_members (
    project_id uuid NOT NULL,
    user_id uuid NOT NULL,
    role text NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT project_members_role_check CHECK ((role = ANY (ARRAY['viewer'::text, 'member'::text, 'admin'::text])))
);


--
-- Name: projects; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.projects (
    id uuid NOT NULL,
    key text NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    lead_id uuid,
    visibility text DEFAULT 'private'::text NOT NULL,
    color text,
    icon text,
    is_archived boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    issue_seq bigint DEFAULT 0 NOT NULL,
    created_by uuid,
    transitions_restricted boolean DEFAULT false NOT NULL,
    CONSTRAINT projects_key_check CHECK ((key ~ '^[A-Z][A-Z0-9]{1,9}$'::text)),
    CONSTRAINT projects_visibility_check CHECK ((visibility = ANY (ARRAY['private'::text, 'internal'::text])))
);


--
-- Name: recent_issues; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.recent_issues (
    user_id uuid NOT NULL,
    issue_id uuid NOT NULL,
    viewed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: saml_assertion_ids; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.saml_assertion_ids (
    provider_id uuid NOT NULL,
    assertion_id text NOT NULL,
    expires_at timestamp with time zone NOT NULL
);


--
-- Name: saved_filter_stars; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.saved_filter_stars (
    user_id uuid NOT NULL,
    filter_id uuid NOT NULL,
    starred_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: saved_filters; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.saved_filters (
    id uuid NOT NULL,
    owner_id uuid NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    oql text NOT NULL,
    visibility text DEFAULT 'private'::text NOT NULL,
    project_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    run_count bigint DEFAULT 0 NOT NULL,
    last_run_at timestamp with time zone,
    name_bidx bytea NOT NULL,
    name_sort text DEFAULT ''::text NOT NULL,
    CONSTRAINT saved_filters_check CHECK (((visibility = 'project'::text) OR (project_id IS NULL))),
    CONSTRAINT saved_filters_visibility_check CHECK ((visibility = ANY (ARRAY['private'::text, 'project'::text, 'public'::text])))
);


--
-- Name: sessions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.sessions (
    token_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    ip_ct bytea,
    user_agent_ct bytea,
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    via_sso boolean DEFAULT false NOT NULL,
    proves_password bytea
);


--
-- Name: sprint_issues; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.sprint_issues (
    issue_id uuid NOT NULL,
    sprint_id uuid NOT NULL,
    project_id uuid NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: sprints; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.sprints (
    id uuid NOT NULL,
    board_id uuid NOT NULL,
    project_id uuid NOT NULL,
    number integer NOT NULL,
    name text NOT NULL,
    goal text DEFAULT ''::text NOT NULL,
    state text DEFAULT 'future'::text NOT NULL,
    start_date date,
    end_date date,
    started_at timestamp with time zone,
    completed_at timestamp with time zone,
    committed_count integer,
    committed_points double precision,
    completed_count integer,
    completed_points double precision,
    incomplete_count integer,
    incomplete_points double precision,
    snapshot jsonb,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT sprints_check CHECK (((start_date IS NULL) OR (end_date IS NULL) OR (start_date <= end_date))),
    CONSTRAINT sprints_check1 CHECK (((state = 'future'::text) OR ((start_date IS NOT NULL) AND (end_date IS NOT NULL) AND (started_at IS NOT NULL)))),
    CONSTRAINT sprints_check2 CHECK (((state <> 'closed'::text) OR (completed_at IS NOT NULL))),
    CONSTRAINT sprints_state_check CHECK ((state = ANY (ARRAY['future'::text, 'active'::text, 'closed'::text])))
);


--
-- Name: sso_flows; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.sso_flows (
    id uuid NOT NULL,
    provider_id uuid NOT NULL,
    state_hash bytea NOT NULL,
    browser_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL
);


--
-- Name: statuses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.statuses (
    id uuid NOT NULL,
    project_id uuid NOT NULL,
    name text NOT NULL,
    category text NOT NULL,
    color text NOT NULL,
    "position" integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT statuses_category_check CHECK ((category = ANY (ARRAY['todo'::text, 'in_progress'::text, 'done'::text])))
);


--
-- Name: users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.users (
    id uuid NOT NULL,
    password_hash text,
    auth_source text DEFAULT 'local'::text NOT NULL,
    is_admin boolean DEFAULT false NOT NULL,
    is_active boolean DEFAULT true NOT NULL,
    preferences jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    last_login_at timestamp with time zone,
    must_change_password boolean DEFAULT false NOT NULL,
    email_ct bytea,
    email_bidx bytea,
    external_id_ct bytea,
    external_id_bidx bytea,
    external_provider_id uuid,
    username_ct bytea NOT NULL,
    username_bidx bytea NOT NULL,
    display_name_ct bytea NOT NULL,
    avatar_url_ct bytea,
    sso_proven_at timestamp with time zone,
    CONSTRAINT users_auth_source_check CHECK ((auth_source = ANY (ARRAY['local'::text, 'ldap'::text, 'saml'::text, 'oidc'::text]))),
    CONSTRAINT users_email_enc_pair CHECK (((email_ct IS NULL) = (email_bidx IS NULL))),
    CONSTRAINT users_external_id_enc_pair CHECK (((external_id_ct IS NULL) = (external_id_bidx IS NULL))),
    CONSTRAINT users_username_enc_pair CHECK (((username_ct IS NULL) = (username_bidx IS NULL)))
);


--
-- Name: workflow_transitions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.workflow_transitions (
    project_id uuid NOT NULL,
    from_status_id uuid NOT NULL,
    to_status_id uuid NOT NULL,
    CONSTRAINT workflow_transitions_check CHECK ((from_status_id <> to_status_id))
);


--
-- Name: audit_log id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.audit_log ALTER COLUMN id SET DEFAULT nextval('public.audit_log_id_seq'::regclass);


--
-- Name: issue_history id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_history ALTER COLUMN id SET DEFAULT nextval('public.issue_history_id_seq'::regclass);


--
-- Name: login_attempts id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.login_attempts ALTER COLUMN id SET DEFAULT nextval('public.login_attempts_id_seq'::regclass);


--
-- Data for Name: _sqlx_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public._sqlx_migrations VALUES (1, 'foundation', '2026-12-27 06:21:27.134511+00', true, '\xec8a468f454caf48b120ef333e331ea642bbbbf6543fb1f4e3898549c54ad9980768f8965123d8596d272aae6b19d604', 12406375);
INSERT INTO public._sqlx_migrations VALUES (2, 'encrypt session pii', '2026-12-27 06:21:27.14751+00', true, '\x3e05f4a11d0e77e247bd5af0538eff8b40cf14506a4e4134294e14899656e86c09d08987965eda600decaaef47c9ee8b', 1011334);
INSERT INTO public._sqlx_migrations VALUES (100, 'identity', '2026-12-27 06:21:27.148765+00', true, '\xc09153780cdcd0c3349db8208238bdd2feee16664265193fe067392434f9af50131fe5f9611dea1ba984f43658d217db', 4400083);
INSERT INTO public._sqlx_migrations VALUES (101, 'login attempt kinds', '2026-12-27 06:21:27.153458+00', true, '\x3b6454a88a596b6fdd80497cbf78162bf35deb212b1764580a5aa46fad393f8931a31bbbe3db3e72d5bc560324893031', 1141417);
INSERT INTO public._sqlx_migrations VALUES (102, 'must change password', '2026-12-27 06:21:27.154851+00', true, '\x7e6d0c168d4d3cd014dc7e9458c74da94fdb11585f6905ee4030e49c7add86eaa6c9faf9835aa98fc0abd0048599a413', 1153334);
INSERT INTO public._sqlx_migrations VALUES (103, 'session via sso', '2026-12-27 06:21:27.156266+00', true, '\x5c833630bca06b0eaaab4ef2d79c785f0bd7dc99cc9a0f8bfc41e93d5911844249bf346e8066e88669a70779c41f5490', 1101833);
INSERT INTO public._sqlx_migrations VALUES (104, 'session password proof', '2026-12-27 06:21:27.157656+00', true, '\x211a6082e77f5122f6f8b75f610240dda075253287d17ad68a969bf5801d3f044dd8832acf9b4cb0f206ed7478a26ec1', 1016750);
INSERT INTO public._sqlx_migrations VALUES (105, 'encrypt email', '2026-12-27 06:21:27.158927+00', true, '\xb2b30a4f4be0ce2000d05276a80f28f34ca84d6d7470e6ddcc536efc0f72566e6dc212e96020505dcf5a83feaa34fa67', 1900083);
INSERT INTO public._sqlx_migrations VALUES (106, 'encrypt external id', '2026-12-27 06:21:27.16107+00', true, '\x000e0869f9d474261c4d5e564239c8a4436619986bb5da518bb7a1038e4afdbb9a54edf103a8f4e6d3dfd0e51bc717cc', 1788417);
INSERT INTO public._sqlx_migrations VALUES (107, 'instance key check', '2026-12-27 06:21:27.163099+00', true, '\x05675f3e71b20eeed501a3c1c132b2dcf94fba204ad8178c0a5b198a71d5cab0070d38765823f99c2402c371f45fa662', 1612792);
INSERT INTO public._sqlx_migrations VALUES (108, 'mcp grants', '2026-12-27 06:21:27.164961+00', true, '\x23b1f7e3bf94c30556cc37456ed11af538466be92308044406334b4d758928df0915d2dcc0f6b8ee318a9de78d890b61', 1331584);
INSERT INTO public._sqlx_migrations VALUES (109, 'encrypt names', '2026-12-27 06:21:27.166542+00', true, '\xa58cd19a109ad80e68775dcb6e32bf401213031285467c3bd621bb3ec09434b66ba5f93221180b7438431baba1ea6598', 1529333);
INSERT INTO public._sqlx_migrations VALUES (110, 'drop plaintext personal data', '2026-12-27 06:21:27.168305+00', true, '\xb5527d1f2d0c9f3bdff5488716ca86396021348fd525ebe174c16d1d4f16d2d818af0729d6f4bf3afac683db87fcb84f', 2303875);
INSERT INTO public._sqlx_migrations VALUES (111, 'invitations', '2026-12-27 06:21:27.170869+00', true, '\x497ea0a71ff9224172f41c39dc938bc8fbd665a0a5a85ba0e249ba705974ebf5321d21e4ad8717ea3dd9924795e26a85', 3480791);
INSERT INTO public._sqlx_migrations VALUES (112, 'token expiry warnings', '2026-12-27 06:21:27.174598+00', true, '\x7b81a5ba187248feae8e134dc4720a830eb7922be8824280cde2cd649fe7bcd3447d98377c1dc3676e0694b191a284ba', 2294083);
INSERT INTO public._sqlx_migrations VALUES (200, 'sso', '2026-12-27 06:21:27.177117+00', true, '\x1a50b8268b6bf228e4a22edddd78a773aaeb24856d8649086102f89e595d70dc02ca842f0d09d4e6550fa2aa5be97def', 5139041);
INSERT INTO public._sqlx_migrations VALUES (201, 'sso stateless flows', '2026-12-27 06:21:27.182529+00', true, '\x2dda812089d002f55c6387b2db53939411ea52f456cf57dc2c3e60cae1c9d3fdc3b6e21cd750a798ee853426bfa93f42', 1512416);
INSERT INTO public._sqlx_migrations VALUES (202, 'sso remove email linking', '2026-12-27 06:21:27.184284+00', true, '\x4c98defb79348cc8938b4b39cb6b6b63171f030f0004c64d7c80e58b96c72002bda9fb6b5f90276849861e31317ce0d5', 1233750);
INSERT INTO public._sqlx_migrations VALUES (203, 'oidc used states', '2026-12-27 06:21:27.185755+00', true, '\xf6929315fd651a316bb1520ccc806cfcb84b6ed2f6adb316f9b88ce4f0c4cdf675f103672ae640974eb353ec97d652d4', 1651375);
INSERT INTO public._sqlx_migrations VALUES (204, 'sso proven identities', '2026-12-27 06:21:27.187673+00', true, '\x2199386ddef110f817a727da88aa4b22dc627cfa4ab98f8a170216b38699fa6c7b2faa8d4aad8a55669145083a236e26', 1634750);
INSERT INTO public._sqlx_migrations VALUES (205, 'sso providers default off', '2026-12-27 06:21:27.189556+00', true, '\x161b90703ee10433c688265c6755a5839062f184b1c7afd631084a09cfea6a5725cb219b2b5098a1ebaa2daebc2cbcb9', 1060708);
INSERT INTO public._sqlx_migrations VALUES (300, 'work tracking', '2026-12-27 06:21:27.19085+00', true, '\x2267b76c8e54a2c9f0531a8ff39ec0e787d6b833fe632574cb6be1b31e09385deebc0e19999cb3ee4dc13049ea7e83f8', 15454208);
INSERT INTO public._sqlx_migrations VALUES (301, 'work ranks access search', '2026-12-27 06:21:27.206604+00', true, '\xfdea1958ea6c0b62d02383528e53254195e7249b1458930352f1bbfcad1c94c38b3b61b29ce2bc509aa80f704ef05956', 7909750);
INSERT INTO public._sqlx_migrations VALUES (500, 'agile', '2026-12-27 06:21:27.214816+00', true, '\x7bcedb0db319fc6ade5c7e53211160782789abde7b2c84788fbf32443fc96cd40a2f0af7e3a398839897ef973e5e4ae9', 10121584);
INSERT INTO public._sqlx_migrations VALUES (501, 'agile wip roles', '2026-12-27 06:21:27.225268+00', true, '\x1b70fbbd928331dcb61262400900c287148ed5333e901770a25fa68a97bab382e75812c505d0e699d9c6921dc1b1bdb7', 1841667);
INSERT INTO public._sqlx_migrations VALUES (600, 'search saved filters', '2026-12-27 06:21:27.227345+00', true, '\xfdaf3c65da9ec20a6e7f6639e64a051091f8ec60405736526ec00fca8dda7a1939b12276a9b5609e9141c232463d68a2', 3993333);
INSERT INTO public._sqlx_migrations VALUES (601, 'search filter runs', '2026-12-27 06:21:27.231591+00', true, '\x33f59406a28290e4876f3aec32913508316873c3dda01af8bc2aff856f672d4372d4f03a41283d64aa4c7008a38faa72', 1213916);
INSERT INTO public._sqlx_migrations VALUES (602, 'search recent issues', '2026-12-27 06:21:27.233039+00', true, '\x6e5efac65d6d9beb8f8f1e18444ed8680b5392cbd712b5be7feb51d4c34fddee59682ba5587dda556f528dc12cad617b', 1961791);
INSERT INTO public._sqlx_migrations VALUES (603, 'saved filter names', '2026-12-27 06:21:27.235252+00', true, '\x619ef5b63b430f7eb8c618d2afd0553db0d4761eeb35a703cd93f6dd41403623b9ea77bc326c743bbfb73e497afedb07', 3471917);
INSERT INTO public._sqlx_migrations VALUES (700, 'portability', '2026-12-27 06:21:27.239008+00', true, '\xc3ab1f3d239e0ae4752ac1ed8aaa477e0d7ee80849471732667bdecba0ad03d3950e14b4d89947cba038989e88ea5333', 3297291);
INSERT INTO public._sqlx_migrations VALUES (800, 'admin', '2026-12-27 06:21:27.242541+00', true, '\x77b3cc748e6f40991f37aae09cf92dfb8d659fb33f686df276d31c4a12a959f26859f857400d106a48be6e72c808e00b', 2621125);
INSERT INTO public._sqlx_migrations VALUES (801, 'audit action prefix', '2026-12-27 06:21:27.245415+00', true, '\xde90997fe52ee7add5b52dc99a392bc51d3f67cbfcab44558d57f72b7ff48e9a011d11c9e4a138e2c9648f4ebf137c50', 1098833);
INSERT INTO public._sqlx_migrations VALUES (802, 'email settings', '2026-12-27 06:21:27.246757+00', true, '\x0b48120d577683f9be1a467c090585f358ae166c5defedd713459b33ad3034bb3eb5cdc4f316cf8efedf3ba1ca34fd4e', 2305500);
INSERT INTO public._sqlx_migrations VALUES (900, 'notifications', '2026-12-27 06:21:27.249329+00', true, '\x89445baaefcfd8b719cd18fbe3dde69ccf7cf4b66b4d0020c268a918bed699c3023671d0d66aba332a595555093cee51', 4500625);
INSERT INTO public._sqlx_migrations VALUES (901, 'notifications fold', '2026-12-27 06:21:27.254069+00', true, '\x44f8dc3af763936bd19749c97b9f752ceef0664026b1cef872b3c8d360fa86d1d9b4e5271b62e6483d07f733043c5c5c', 1874042);
INSERT INTO public._sqlx_migrations VALUES (902, 'pi values', '2026-12-27 06:21:27.256243+00', true, '\xb9e724dd6d78cd69f57a827d663147147c547673d0d92596cbe1dfdbb1cd5fafbad252682f40d9257918137b3e9d5562', 4058542);


--
-- Data for Name: api_token_expiry_warnings; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: api_token_warning_emails; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: api_tokens; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.api_tokens VALUES ('01a2b629-4820-723f-bc3c-bc75ff9ac186', '01a2b629-473d-76aa-8363-e745f79814c0', 'test', '\x432b130f26d6c269de6d75317b97e54150ac553df7d3fc1ccdf96eda3b86e65c', 'odk_0MCU', '{}', '2026-12-27 06:21:28.502194+00', NULL, NULL, NULL, '{}');
INSERT INTO public.api_tokens VALUES ('01a2b629-473b-73a7-af70-a4fa5613dcc5', '01a2b629-4657-76f5-84c6-80f4ae94143b', 'test', '\x45910974184b158113a29440d5b37b8be72449a7e5d1ffe99ef4bfac810826c4', 'odk_nlGK', '{}', '2026-12-27 06:21:28.273836+00', '2026-12-27 06:21:28.64928+00', NULL, NULL, '{}');
INSERT INTO public.api_tokens VALUES ('01a2b629-4570-753b-b947-01309493b575', '01a2b629-448d-73b1-9223-e31f99be507b', 'test', '\x61ac8eea382ce0acd4422527de1938fed6c8d20509e3afef405b88901ae8ccc3', 'odk_BKYM', '{}', '2026-12-27 06:21:27.81373+00', '2026-12-27 06:21:28.715024+00', NULL, NULL, '{}');
INSERT INTO public.api_tokens VALUES ('01a2b629-4655-7737-a436-59cc88df2fe2', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'test', '\xcd6d5b7cf27d583a81d9612d846adf6cb127a60db77b93d5629674ac179cfe6c', 'odk_kGiS', '{}', '2026-12-27 06:21:28.042881+00', '2026-12-27 06:21:28.732631+00', NULL, NULL, '{}');
INSERT INTO public.api_tokens VALUES ('01a2b629-4488-7104-9d54-377a32610ece', '01a2b629-43a2-7146-87e8-637b16a22bf1', 'test', '\x6c9cb08c6d7984cd13f2f00864d01cfcc26218390499ca9ff927567a756aa9f1', 'odk_SgVe', '{}', '2026-12-27 06:21:27.583441+00', '2026-12-27 06:21:28.898042+00', NULL, NULL, '{}');


--
-- Data for Name: audit_log; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.audit_log VALUES (1, '2026-12-27 06:21:28.512205+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'project.create', 'project', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"key": "OXI", "name": "Project OXI"}');
INSERT INTO public.audit_log VALUES (2, '2026-12-27 06:21:28.531527+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'project.member_added', 'user', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"role": "member"}');
INSERT INTO public.audit_log VALUES (3, '2026-12-27 06:21:28.536206+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'project.member_added', 'user', '01a2b629-4657-76f5-84c6-80f4ae94143b', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"role": "viewer"}');
INSERT INTO public.audit_log VALUES (4, '2026-12-27 06:21:28.654866+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'issue.delete', 'issue', '01a2b629-4871-7694-a263-7b8a9b19e009', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"key": "OXI-5", "summary": "Deleted later"}');
INSERT INTO public.audit_log VALUES (5, '2026-12-27 06:21:28.662587+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'workflow.updated', 'workflow', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{}');
INSERT INTO public.audit_log VALUES (6, '2026-12-27 06:21:28.669253+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'board.create', 'board', '01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"kind": "scrum", "name": "Team board"}');
INSERT INTO public.audit_log VALUES (7, '2026-12-27 06:21:28.683829+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'sprint.create', 'sprint', '01a2b629-48d8-7185-8d07-3b2bd2087675', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"name": "Sprint 1", "board_id": "01a2b629-48ca-7773-95b2-b09571a0958d"}');
INSERT INTO public.audit_log VALUES (8, '2026-12-27 06:21:28.708411+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'sprint.start', 'sprint', '01a2b629-48d8-7185-8d07-3b2bd2087675', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"committed_count": 2, "committed_points": 3.5}');
INSERT INTO public.audit_log VALUES (9, '2026-12-27 06:21:28.716905+00', '01a2b629-448d-73b1-9223-e31f99be507b', 'filter.create', 'saved_filter', '01a2b629-48f7-76b2-82b9-1c6b6a9d17da', NULL, '{"name": "OXI hot", "visibility": "project"}');
INSERT INTO public.audit_log VALUES (10, '2026-12-27 06:21:28.730501+00', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'filter.create', 'saved_filter', '01a2b629-4905-7096-897b-65ce2788913d', NULL, '{"name": "OXI mine", "visibility": "private"}');
INSERT INTO public.audit_log VALUES (11, '2026-12-27 06:21:28.781787+00', '01a2b629-43a2-7146-87e8-637b16a22bf1', 'export.request', 'export', '01a2b629-4939-70f0-9dbd-a3f88c8449f7', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"scope": "project", "project_ids": ["01a2b629-482e-7358-bbc7-bd4f4c8368ba"], "include_emails": false, "include_password_hashes": false}');
INSERT INTO public.audit_log VALUES (12, '2026-12-27 06:21:28.900798+00', '01a2b629-43a2-7146-87e8-637b16a22bf1', 'export.download', 'export', '01a2b629-4939-70f0-9dbd-a3f88c8449f7', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '{"bytes": 4080, "sha256": "9b71b17d4a51912dc35ac48a97d3b9d1e1163ea081266e74df0abe8c9ae91546"}');


--
-- Data for Name: auth_providers; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: auth_settings; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.auth_settings VALUES (true, true, '2026-12-27 06:21:27.177117+00');


--
-- Data for Name: board_column_statuses; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.board_column_statuses VALUES ('01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-48ca-7773-95b2-b0968cb04a3d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4836-779b-8ff4-f113a24a1530', 0);
INSERT INTO public.board_column_statuses VALUES ('01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-48ca-7773-95b2-b097997ab634', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4837-7514-b566-98e026c15dcc', 0);
INSERT INTO public.board_column_statuses VALUES ('01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-48ca-7773-95b2-b09818964a3f', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4837-7514-b566-98e152472fdc', 0);
INSERT INTO public.board_column_statuses VALUES ('01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-48ca-7773-95b2-b09975d0606f', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4837-7514-b566-98e237240900', 0);


--
-- Data for Name: board_columns; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.board_columns VALUES ('01a2b629-48ca-7773-95b2-b0968cb04a3d', '01a2b629-48ca-7773-95b2-b09571a0958d', 'To Do', 0, NULL, NULL, 'soft');
INSERT INTO public.board_columns VALUES ('01a2b629-48ca-7773-95b2-b097997ab634', '01a2b629-48ca-7773-95b2-b09571a0958d', 'In Progress', 1, NULL, NULL, 'soft');
INSERT INTO public.board_columns VALUES ('01a2b629-48ca-7773-95b2-b09818964a3f', '01a2b629-48ca-7773-95b2-b09571a0958d', 'In Review', 2, NULL, NULL, 'soft');
INSERT INTO public.board_columns VALUES ('01a2b629-48ca-7773-95b2-b09975d0606f', '01a2b629-48ca-7773-95b2-b09571a0958d', 'Done', 3, NULL, NULL, 'soft');


--
-- Data for Name: board_ranks; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: boards; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.boards VALUES ('01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Team board', 'scrum', NULL, NULL, 'none', 'project', false, NULL, 1, '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.669253+00', '2026-12-27 06:21:28.669253+00', 'member', 1);


--
-- Data for Name: comments; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.comments VALUES ('01a2b629-4899-727a-a20b-9cfd6261d1ab', '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'Looks **good**', '2026-12-27 06:21:28.621497+00', '2026-12-27 06:21:28.621497+00');
INSERT INTO public.comments VALUES ('01a2b629-489e-75af-a30f-8471b9927397', '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'Second thought', '2026-12-27 06:21:28.62725+00', '2026-12-27 06:21:28.62725+00');
INSERT INTO public.comments VALUES ('01a2b629-48a3-7355-b9e7-d1611b6a83f8', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'Repro attached', '2026-12-27 06:21:28.632088+00', '2026-12-27 06:21:28.632088+00');
INSERT INTO public.comments VALUES ('01a2b629-4909-71a2-821a-e04c102bfcdf', '01a2b629-484c-7077-a7c7-7ff9f84d47ed', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '@oxi_viewer please write to ', '2026-12-27 06:21:28.734332+00', '2026-12-27 06:21:28.734332+00');


--
-- Data for Name: email_settings; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: instance_key_check; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.instance_key_check VALUES (true, '\xd8586b8246c9c483da0d0c598e6afde6cabd5938675adb8170c6ab8cb0a2768d', '2026-12-27 06:21:27.349817+00');


--
-- Data for Name: instance_settings; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.instance_settings VALUES (true, '{}', 0, '2026-12-27 06:21:27.242541+00', NULL);


--
-- Data for Name: invitations; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: issue_history; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.issue_history VALUES (1, '01a2b629-4865-7301-958e-f103e5cb4201', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.59808+00', 'status', '{"id": "01a2b629-4836-779b-8ff4-f113a24a1530", "name": "To Do", "color": "#64748b", "category": "todo"}', '{"id": "01a2b629-4837-7514-b566-98e026c15dcc", "name": "In Progress", "color": "#3b82f6", "category": "in_progress"}');
INSERT INTO public.issue_history VALUES (2, '01a2b629-4865-7301-958e-f103e5cb4201', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.604494+00', 'status', '{"id": "01a2b629-4837-7514-b566-98e026c15dcc", "name": "In Progress", "color": "#3b82f6", "category": "in_progress"}', '{"id": "01a2b629-4837-7514-b566-98e237240900", "name": "Done", "color": "#22c55e", "category": "done"}');
INSERT INTO public.issue_history VALUES (3, '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.610524+00', 'status', '{"id": "01a2b629-4836-779b-8ff4-f113a24a1530", "name": "To Do", "color": "#64748b", "category": "todo"}', '{"id": "01a2b629-4837-7514-b566-98e026c15dcc", "name": "In Progress", "color": "#3b82f6", "category": "in_progress"}');
INSERT INTO public.issue_history VALUES (4, '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.617776+00', 'summary', '"Totals off by one cent"', '"Totals off by one cent (EUR)"');
INSERT INTO public.issue_history VALUES (5, '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.618085+00', 'labels', '[]', '["money"]');
INSERT INTO public.issue_history VALUES (6, '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.640139+00', 'links', 'null', '{"kind": "blocks", "issue": "OXI-2", "issue_id": "01a2b629-485a-779d-a096-54977979f30d"}');
INSERT INTO public.issue_history VALUES (7, '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.640903+00', 'links', 'null', '{"kind": "is_blocked_by", "issue": "OXI-4", "issue_id": "01a2b629-486b-77c2-8907-4d0bbec32e91"}');
INSERT INTO public.issue_history VALUES (8, '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.646795+00', 'links', 'null', '{"kind": "relates_to", "issue": "OXI-1", "issue_id": "01a2b629-484c-7077-a7c7-7ff9f84d47ed"}');
INSERT INTO public.issue_history VALUES (9, '01a2b629-484c-7077-a7c7-7ff9f84d47ed', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.647537+00', 'links', 'null', '{"kind": "relates_to", "issue": "OXI-2", "issue_id": "01a2b629-485a-779d-a096-54977979f30d"}');
INSERT INTO public.issue_history VALUES (10, '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.701133+00', 'sprint', 'null', '{"id": "01a2b629-48d8-7185-8d07-3b2bd2087675", "name": "Sprint 1"}');
INSERT INTO public.issue_history VALUES (11, '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.701439+00', 'sprint', 'null', '{"id": "01a2b629-48d8-7185-8d07-3b2bd2087675", "name": "Sprint 1"}');


--
-- Data for Name: issue_links; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.issue_links VALUES ('01a2b629-48aa-7330-a5cb-8ba4e0093517', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-485a-779d-a096-54977979f30d', 'blocks', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.637872+00');
INSERT INTO public.issue_links VALUES ('01a2b629-48b1-705d-864e-94692360a788', '01a2b629-485a-779d-a096-54977979f30d', '01a2b629-484c-7077-a7c7-7ff9f84d47ed', 'relates', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.645788+00');


--
-- Data for Name: issue_types; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.issue_types VALUES ('01a2b629-4834-747a-aa0e-265335806d6d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Epic', '', 'bolt', '#a855f7', 1, 0, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.issue_types VALUES ('01a2b629-4835-748a-bd04-df47950d0cbe', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Story', '', 'bookmark', '#22c55e', 0, 1, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.issue_types VALUES ('01a2b629-4835-748a-bd04-df48b68ad89b', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Task', '', 'check-square', '#3b82f6', 0, 2, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.issue_types VALUES ('01a2b629-4835-748a-bd04-df4918b6d67f', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Bug', '', 'bug', '#ef4444', 0, 3, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.issue_types VALUES ('01a2b629-4836-779b-8ff4-f11238b2032e', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Sub-task', '', 'subtask', '#64748b', -1, 4, '2026-12-27 06:21:28.512205+00');


--
-- Data for Name: issue_watchers; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.issue_watchers VALUES ('01a2b629-484c-7077-a7c7-7ff9f84d47ed', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.543477+00');
INSERT INTO public.issue_watchers VALUES ('01a2b629-485a-779d-a096-54977979f30d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.556762+00');
INSERT INTO public.issue_watchers VALUES ('01a2b629-4865-7301-958e-f103e5cb4201', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.568192+00');
INSERT INTO public.issue_watchers VALUES ('01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.57487+00');
INSERT INTO public.issue_watchers VALUES ('01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.632088+00');
INSERT INTO public.issue_watchers VALUES ('01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-4657-76f5-84c6-80f4ae94143b', '2026-12-27 06:21:28.650951+00');


--
-- Data for Name: issues; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.issues VALUES ('01a2b629-4865-7301-958e-f103e5cb4201', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 3, '01a2b629-4836-779b-8ff4-f11238b2032e', '01a2b629-4837-7514-b566-98e237240900', 'Validate CVC', '', 'medium', NULL, '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{}', NULL, NULL, '01a2b629-485a-779d-a096-54977979f30d', '2026-12-27 06:21:28.568192+00', '2026-12-27 06:21:28.601785+00', '2026-12-27 06:21:28.601785+00', 'i00003y283y8');
INSERT INTO public.issues VALUES ('01a2b629-485a-779d-a096-54977979f30d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 2, '01a2b629-4835-748a-bd04-df47950d0cbe', '01a2b629-4836-779b-8ff4-f113a24a1530', 'Card form', '', 'high', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{}', '2027-01-15', 3.5, '01a2b629-484c-7077-a7c7-7ff9f84d47ed', '2026-12-27 06:21:28.556762+00', '2026-12-27 06:21:28.62725+00', NULL, 'i00001z141z4');
INSERT INTO public.issues VALUES ('01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 4, '01a2b629-4835-748a-bd04-df47950d0cbe', '01a2b629-4837-7514-b566-98e026c15dcc', 'Totals off by one cent (EUR)', '', 'highest', NULL, '01a2b629-448d-73b1-9223-e31f99be507b', '{money}', NULL, NULL, NULL, '2026-12-27 06:21:28.57487+00', '2026-12-27 06:21:28.632088+00', NULL, 'i00005x3c5xc');
INSERT INTO public.issues VALUES ('01a2b629-484c-7077-a7c7-7ff9f84d47ed', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 1, '01a2b629-4834-747a-aa0e-265335806d6d', '01a2b629-4836-779b-8ff4-f113a24a1530', 'Checkout revamp', '## Why

Because *speed*.', 'medium', NULL, '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{q3,payments}', NULL, NULL, NULL, '2026-12-27 06:21:28.543477+00', '2026-12-27 06:21:28.734332+00', NULL, 'i00000000000');


--
-- Data for Name: jobs; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.jobs VALUES ('01a2b629-485d-742e-81a2-063492fd1178', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.556762Z", "fields": [], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-485a-779d-a096-54977979f30d", "resolved": false, "mentioned": [], "comment_id": null, "assigned_to": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "new_comment": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.556762+00', NULL, NULL, NULL, '{"notified": 0}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.556762+00', '2026-12-27 06:21:28.743689+00');
INSERT INTO public.jobs VALUES ('01a2b629-4881-768b-a5a0-9f52d0e61416', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.592298Z", "fields": ["status"], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-4865-7301-958e-f103e5cb4201", "resolved": false, "mentioned": [], "comment_id": null, "assigned_to": null, "new_comment": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.592298+00', NULL, NULL, NULL, '{"notified": 0}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.592298+00', '2026-12-27 06:21:28.748987+00');
INSERT INTO public.jobs VALUES ('01a2b629-4888-76a1-a71d-4ebc4c07711c', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.601785Z", "fields": ["status"], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-4865-7301-958e-f103e5cb4201", "resolved": true, "mentioned": [], "comment_id": null, "assigned_to": null, "new_comment": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.601785+00', NULL, NULL, NULL, '{"notified": 0}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.601785+00', '2026-12-27 06:21:28.752286+00');
INSERT INTO public.jobs VALUES ('01a2b629-488e-756d-a42f-694341460610', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.607869Z", "fields": ["status"], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-486b-77c2-8907-4d0bbec32e91", "resolved": false, "mentioned": [], "comment_id": null, "assigned_to": null, "new_comment": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.607869+00', NULL, NULL, NULL, '{"notified": 2}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.607869+00', '2026-12-27 06:21:28.758378+00');
INSERT INTO public.jobs VALUES ('01a2b629-4895-744f-958d-8942abc4588b', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.613892Z", "fields": ["summary", "labels"], "actor_id": "01a2b629-448d-73b1-9223-e31f99be507b", "issue_id": "01a2b629-486b-77c2-8907-4d0bbec32e91", "resolved": false, "mentioned": [], "comment_id": null, "assigned_to": null, "new_comment": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.613892+00', NULL, NULL, NULL, '{"notified": 2}', '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.613892+00', '2026-12-27 06:21:28.764446+00');
INSERT INTO public.jobs VALUES ('01a2b629-489b-71a9-9d62-c841c9b37425', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.621497Z", "fields": [], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-485a-779d-a096-54977979f30d", "resolved": false, "mentioned": [], "comment_id": "01a2b629-4899-727a-a20b-9cfd6261d1ab", "assigned_to": null, "new_comment": true}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.621497+00', NULL, NULL, NULL, '{"notified": 0}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.621497+00', '2026-12-27 06:21:28.767235+00');
INSERT INTO public.jobs VALUES ('01a2b629-489f-74da-9e24-8d713ae18728', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.627250Z", "fields": [], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-485a-779d-a096-54977979f30d", "resolved": false, "mentioned": [], "comment_id": "01a2b629-489e-75af-a30f-8471b9927397", "assigned_to": null, "new_comment": true}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.62725+00', NULL, NULL, NULL, '{"notified": 0}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.62725+00', '2026-12-27 06:21:28.770052+00');
INSERT INTO public.jobs VALUES ('01a2b629-48a4-72de-b8f8-2c9561aa2e4e', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.632088Z", "fields": [], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-486b-77c2-8907-4d0bbec32e91", "resolved": false, "mentioned": [], "comment_id": "01a2b629-48a3-7355-b9e7-d1611b6a83f8", "assigned_to": null, "new_comment": true}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.632088+00', NULL, NULL, NULL, '{"notified": 2}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.632088+00', '2026-12-27 06:21:28.77451+00');
INSERT INTO public.jobs VALUES ('01a2b629-490c-77c0-8502-39fb34e1f50d', 'notifications.fanout', '{"at": "2026-12-27T06:21:28.734332Z", "fields": [], "actor_id": "01a2b629-4571-72e3-bbb2-965ffc2efe11", "issue_id": "01a2b629-484c-7077-a7c7-7ff9f84d47ed", "resolved": false, "mentioned": ["01a2b629-4657-76f5-84c6-80f4ae94143b"], "comment_id": "01a2b629-4909-71a2-821a-e04c102bfcdf", "assigned_to": null, "new_comment": true}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.734332+00', NULL, NULL, NULL, '{"notified": 1}', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '2026-12-27 06:21:28.734332+00', '2026-12-27 06:21:28.779012+00');
INSERT INTO public.jobs VALUES ('01a2b629-49a8-739c-ba0d-868356e1cce8', 'portability.cleanup', '{}', 'queued', 0, 0, 3, '2026-12-28 06:22:28.856158+00', NULL, NULL, NULL, NULL, NULL, '2026-12-27 06:21:28.876575+00', NULL);
INSERT INTO public.jobs VALUES ('01a2b629-4939-70f0-9dbd-a3f88c8449f7', 'portability.export', '{"scope": "project", "project_ids": ["01a2b629-482e-7358-bbc7-bd4f4c8368ba"], "include_emails": false, "include_password_hashes": false}', 'succeeded', 1, 1, 3, '2026-12-27 06:21:28.781787+00', NULL, NULL, NULL, '{"bytes": 4080, "counts": {"links": 2, "users": 3, "boards": 1, "issues": 4, "history": 11, "members": 3, "sprints": 1, "comments": 4, "projects": 1, "settings": 0, "statuses": 4, "watchers": 6, "providers": 0, "board_ranks": 0, "issue_types": 5, "transitions": 2, "filter_stars": 1, "board_columns": 4, "saved_filters": 1, "sprint_issues": 2}, "sha256": "9b71b17d4a51912dc35ac48a97d3b9d1e1163ea081266e74df0abe8c9ae91546", "filename": "oxidocket-oxi-20261227T062128Z.tar.zst", "warnings": [], "archive_id": "01a2b629-4939-70f0-9dbd-a3f88c8449f7", "expires_at": "2026-12-28T06:21:28.856158Z", "download_url": "/api/v1/exports/01a2b629-4939-70f0-9dbd-a3f88c8449f7/download"}', '01a2b629-43a2-7146-87e8-637b16a22bf1', '2026-12-27 06:21:28.781787+00', '2026-12-27 06:21:28.894851+00');


--
-- Data for Name: login_attempts; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: notification_events; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.notification_events VALUES ('01a2b629-485d-742e-81a2-063492fd1178', '2026-12-27 06:21:28.741033+00');
INSERT INTO public.notification_events VALUES ('01a2b629-4881-768b-a5a0-9f52d0e61416', '2026-12-27 06:21:28.745252+00');
INSERT INTO public.notification_events VALUES ('01a2b629-4888-76a1-a71d-4ebc4c07711c', '2026-12-27 06:21:28.750052+00');
INSERT INTO public.notification_events VALUES ('01a2b629-488e-756d-a42f-694341460610', '2026-12-27 06:21:28.753317+00');
INSERT INTO public.notification_events VALUES ('01a2b629-4895-744f-958d-8942abc4588b', '2026-12-27 06:21:28.759425+00');
INSERT INTO public.notification_events VALUES ('01a2b629-489b-71a9-9d62-c841c9b37425', '2026-12-27 06:21:28.765457+00');
INSERT INTO public.notification_events VALUES ('01a2b629-489f-74da-9e24-8d713ae18728', '2026-12-27 06:21:28.768286+00');
INSERT INTO public.notification_events VALUES ('01a2b629-48a4-72de-b8f8-2c9561aa2e4e', '2026-12-27 06:21:28.77108+00');
INSERT INTO public.notification_events VALUES ('01a2b629-490c-77c0-8502-39fb34e1f50d', '2026-12-27 06:21:28.775567+00');


--
-- Data for Name: notification_settings; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: notifications; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.notifications VALUES ('01a2b629-4924-7284-8e35-c7630996c67b', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-448d-73b1-9223-e31f99be507b', '{updated}', '{labels,summary}', NULL, 1, '2026-12-27 06:21:28.613892+00', '2026-12-27 06:21:28.613892+00', NULL, 0);
INSERT INTO public.notifications VALUES ('01a2b629-4924-7284-8e35-c7641bec3ec9', '01a2b629-4657-76f5-84c6-80f4ae94143b', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-448d-73b1-9223-e31f99be507b', '{updated}', '{labels,summary}', NULL, 1, '2026-12-27 06:21:28.613892+00', '2026-12-27 06:21:28.613892+00', NULL, 0);
INSERT INTO public.notifications VALUES ('01a2b629-491e-7579-99e3-0113a8f59d57', '01a2b629-448d-73b1-9223-e31f99be507b', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{commented,updated}', '{status}', '01a2b629-48a3-7355-b9e7-d1611b6a83f8', 2, '2026-12-27 06:21:28.607869+00', '2026-12-27 06:21:28.632088+00', NULL, 1);
INSERT INTO public.notifications VALUES ('01a2b629-491e-7579-99e3-0114d4a77fae', '01a2b629-4657-76f5-84c6-80f4ae94143b', '01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{commented,updated}', '{status}', '01a2b629-48a3-7355-b9e7-d1611b6a83f8', 2, '2026-12-27 06:21:28.607869+00', '2026-12-27 06:21:28.632088+00', NULL, 1);
INSERT INTO public.notifications VALUES ('01a2b629-4934-75c7-9345-78ef03127051', '01a2b629-4657-76f5-84c6-80f4ae94143b', '01a2b629-484c-7077-a7c7-7ff9f84d47ed', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4571-72e3-bbb2-965ffc2efe11', '{mentioned}', '{}', '01a2b629-4909-71a2-821a-e04c102bfcdf', 1, '2026-12-27 06:21:28.734332+00', '2026-12-27 06:21:28.734332+00', NULL, 1);


--
-- Data for Name: oidc_used_states; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: pi_value_aliases; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: pi_values; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.pi_values VALUES ('01a2b629-4909-71a2-821a-e04d6eafe2b1', 'email', 'comments', '01a2b629-4909-71a2-821a-e04c102bfcdf', 'body', '\x011946303e770ad7faf03486c2c7c6a4bf951cf42a0aaff87b470cf03ded5405deaf722aa93cafa9b8fa73581c6ffa94f9b77e57297ea573', '\xdf725658ba9f18ba0544f006e7ec092a0089173094cd554b31afe4c8cb94cd89', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '2026-12-27 06:21:28.734332+00');


--
-- Data for Name: portability_archives; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.portability_archives VALUES ('01a2b629-4939-70f0-9dbd-a3f88c8449f7', 'export', 'project', 'oxidocket', '{01a2b629-482e-7358-bbc7-bd4f4c8368ba}', '01a2b629-43a2-7146-87e8-637b16a22bf1', 'oxidocket-oxi-20261227T062128Z.tar.zst', 4080, '9b71b17d4a51912dc35ac48a97d3b9d1e1163ea081266e74df0abe8c9ae91546', '2026-12-27 06:21:28.876575+00', '2026-12-28 06:21:28.856158+00', NULL, NULL, NULL, NULL, NULL);


--
-- Data for Name: portability_chunks; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.portability_chunks VALUES ('01a2b629-4939-70f0-9dbd-a3f88c8449f7', 0, '\x018bd8d081a5f6a5f9a0b79dab146648e79eb8ce886e495c255e02bd685e22dbeb9309d05bb0810648cb724a2a675ed133457862c354a364bd23fd688e173f64ec4f577cca93b6c68e313531abb545bc60f33f682c55a7eb6bcfa012c6d23fda78b09c6335d2f1c954287fb0c798fe9caf6d3b2cb52dd5dca50c7fa9450cd37cd38b86b7387b79b9fbc9a1c2b331791e0bc311fe7a245e1c9da576adc2bcb32ff97237cf5a24451a8125ed265d9bfaba7dff08538c2547248c04e076e080c5e3b5cc054c47d7c4bc9506a7013bbe93f690d304936a8d45670b64fab20be9bb7c302325c8aa3bdc894db4a032d69388c59304838bbb594be5e8adcbf6b15b22e075911f792ff88723b597c2f50e98ad358303d444d81f5b73daa3da76506110123a87302e40b421e152a32132c3007a573cd765c2d2a07bb0988aa6f85024ec038b5b432a57d3640b271a53a59884c5506aaed6264c08cf0e36df6739e70cda00094f3a69542bbda94770e100404cd4806d9032817d91dec77e6bb2ac4fcc03912fb790bbca7a90c0f5158f01877aa580ee5d9f326fbfd44e9cf232b32dddda5b78a3cba1976ea09271609363676efed831ac6ab665a63dae7fee22257c9d2e5e13d5372fd5b44e806a185ca450eb50e11f7ae7f064a5730f5712647318e76888fcd64a738bd42f503ce338f7e3f16e642d07720a46cb30809ce913f9198fe4220c9ab6add250c04bed2311a64a6c41ef2fe585871e76f81179f4f89ac0837fa1454310a4ba6de55882e074a561b077c42245b8d1b8ea7ce53b8aa0998c5fea28fcd8847d848c1db9a21a5d36dfb43cb8acd57ef5c0e1398d105a3f93f45835e11c6de03c16e12ce6218c1fde9009d907395d7a8970413a70dc81f51cf2db78aa0630fd2152ca9b0243bc89c31791355dae5e41c190732c3c82bfdef1a104e6fb3d5846050ebb42357a3cc6e26206ba1a22f058f7181ab8f3efaab5ddedf217ae024de4462b292b810ae21ef947938b86541041f452b99425ad7fddca6f6c025496ae36a32a78870de342f4686b20bcf431130565b6000aeda923f6c19ae2e3dae1e794cfc7dce49142fdd4ffe8ecf9d95c9a0078fa48aab008d54f7f01e96ec40de08e1df8d86e0c0a5dcfb47796a027b4face7c323bdd1d72167be48aa8b391607d2d6302515838519442ec17e21d55fcdda4253d48375da805a00e9bab45be40bf5d740c9f144dde95ad78142ea56e5754d28ca599fa15eca7f042afcb7e17a83310cfe7475bc0e8c927c2fbdc204906fed97cff9f99a34e9fef27d5d99e2e36bf8443c66f1031729b3d82da2e49fe5a3be00a13a1e9ad9b88d053288ad12a39168d0109ea0f274b537e288e7243cf463cd3e70c6012d29396066daa7108b3cd48095b34f0a14de72d43e30676c59a3d9cfe33e3e2204cb50a798b0ce22943a73a46d448e2f5a61f6fad3dda7e4b2a899800b046c5e8aefe02e0eb2f82fe003b57de9007070394a1f98b11c1af642306439598489f0015d8f981948ae498a9d1f3f7646dc5fc893fa8dd0d9163512ff4814de0b2e98ad059d56e190352fc74a6574c1e73caf0120638b861107d84a1a1575e38c11395b8c437014e377355df26182514c55695dde3462ab658f0984f41d165eca880d83a456f6317133c39b73c8d348d9a34cc56e9bd7368fd0558e4743727ddf8671b3740b235597578e5e4887ac72b0d1b3c74522b81cbb829a9636e5958c1f0825c95e7c59f5865a8cdc0ee48fefa92c280eb8dc39beee41eee1c13f483aaecb3ef6e171bbe9acadc34cf75a07a28783a8f920a9935eb49b1f40fc6460694fedc725bb79297920ef3ea8d45cf7984258d76b2fe7ff0acf95e8270a68880175cffdf93cb92840a2c5b62b07c20462b77fd6b2723f4656475dd6e872dd12b8ac38d4f8af61f2fae027919d8e93039ea046fdd07cf7fa3dcf0d8404bbbc6a1a3702b109cdf0e220a65de91c7271431042ce7e183adfbaaf022c3ad0ba9e88ccaed1485a02723402afacb55efad8553bba21d0c71f00674526b6bd83ef62ff018b174a4f14d682e62c59752c01d90cddee3682632ea2ccf13944dc8c2135fa9b05edd63c2713106aa34b8b01032ae2ca89fc5a0525ed98e1bd0ce16fb63c737ad73753a7a14fe5fc39210156313474cf0f0c152f8a5c69a196c372b2b7832314443ae542b24923eac6aefd5063a7aa60e0515a53429c6c80590e21e2d60d1d6d10ae48a55f9aa26688d03f07be43afaa8eae229e8f1be60e9f4783766f513de52f10773cff8a8f3d55d033d3111345323279c2f414734dfd9d4d0337e500b76c2f225dc93ce9ae3885959e1a213a0b4c6b4bf6c3b5b490031be46118ddd4a29d6c4c16f5f9f230b99f4abe17d87ffe026586eadf42037adc4b8d74c5714c7c262caf9fca4535c7ebd4e5efdb3317eddb8c44dcead0848f452ea54403dcb89f3d138b33e47e02298a44d37b4a6da495f7947a1184f832033c7ca56709218e0141f8677e5ebb94e098efe5bc5e1220302ebc2df486941977a792d94337b91b5a5fe007d323d048123cc420c105214628d24c89f782aab329b8d4a153a6adce3f1a57997204f12521d99e48b0a010b6fa3231abe39b3c21c4a6b30240ed447889419a2506efdf2c781b88099947573b6d2a58456e8546840d01fda0a6839755f01709cbca4986b12f84cdbe8783eea8ba6d6d25c8c5ec8a6e6ede86b60095980a63fa769bf3d14ca0111cc606c238713602a74ffcfd8a478807cc2d71b67f1b66256520c589e03f46f7684c109eef8853b502dcc5796df43582c571cc8cf61eb2c8b4f9253e5651c5868b51cb234ab0c8940c0039c6428170fd348ee956e06cf7570c9cbdea2fa6030b18a107819fa88381836fa5bb7351fae1748b5b2d6bd1a9c1b08bbe8fb562a134a7a5b9bb3f7c6ef4a75fc71db9a378f986feae3bb8c375cc5f9e88cf31e2d2b37ffc52bd8c00727bb6a307740908a730ce5cb7ea3d75ac56680fc5ab2dad0f17b728666a97c1cc959a33b6d3b70301e9ff81072b6c0d7a63a76c9b10a6003c4b88868b90c063e7d1eec6dd4c6476d13e25b95358ac4bbcf2e48605b50b2fd80ade9021945e4c1d0090dca3efa667c84483de9426343f771fafd65d728d7d5f327fb4256a832312d0d89cf75980a852ba9ad874ab2fd0a1d344b44071eea5b517779ae39e69008d6075a00df56c60073686401e3cccbdfd54ccaa066699ae235e7453ff79f966601bffb80479ea70e78ca7ce001427fe6b585b81953b05dce2b76a2554ae7cf25702850d752ad07e699629ac4e0771a91ced59f16ffddaec3d907a8b36a74ff0002a2d1014b73a2ecb24afe566cdaddb74bf653a12f27cc210904086afc987a2a7de8b23aa8e27f7bd04fdef8f210c37f180b43abffae197aa90612601cc8607d55bd47eb0f05985c30939669e30d88bd875554097a039cd2b45f039141d7d620d1d23d59b4046a1b203371db4bd049bf0497cf2470959200de677255cfb871c25abd3c9384e2807cf23dec9b03a8c30d0837449335aec68b44e34ddb9911261c1cb181d771be4556d19d333838097991502286dcce4285c0cde0a52ab407e2857bb2e46c916733234e67187af80756e2936097f0fe79b4c806c1d9d54d9dad888dfd79bbd3c967e68d97eb1d03ff9174d87b2b9a714a6689327a6e3f5b55dd0d4f110ca8e1aa6f6c1b7188b98d7c74602fd13d1bb55568dc451195374ae3b829bb837594cd2690b3c5b8b2cce0700abdcdf48abe1952acf365a981aa95d5a69b916d8527df7276bee1cffe5035ebec5ce1362271885e65c2b8181a975e99bd1520d00b707649a9d89b1efdf81fe54ee3d405e13985709673300ed7e99934bb2e5b7b9356919cb50be221aa1588ac77e293b8b3643497eecbdd52ced0e0d309742d7b6610f4ea31482e6d8e5493ce05814bc721ed13dc21f5f08cc35bb4e866cf3a4849734de728b6da594a8364ce68a6f11ac18d3a3ce2a704b82e71f0a40de18175299fb9b02294dc111235419a6bd46fd2b86769e2a02921d7caa88d45da101ff4b464f8105aa07420173004d8527b43116d4e88b942a8975af3e8e07dbedf5dc4d8f2b7a4fc25414903d4a99c9cda08db16ae0bac9e24ad7ead026f1b650aefef57165479a40d24269e808c763a0ab06e871a4635d2c75f18265713a0183c5b8143384057923485cd8981a97433e6e92dc06e36814dafc10e00cdae611ce3e575399fa91160b3ff4b2918b75ac5e73ad118240316942c7db26d91ec2c2d9b2ab0c5842cd82429d1f324a1d5d30aff0be791370d260fc555ca67d20d0b87be2699a869ff89a11427a6dc834f5d9cf3b43f0ae60711da07801905e7e9e3892379da289a6756795f529f99e603f8dd00b7edd3d3267e6ebc535932b429ce817b22b4347599d6c8a2249365c20f131b36fbb04cd667a1cd93048eb70e9a21b42f792c3ef0ca00b2dd6a6a8a81b44527c9a475240e1d79a6b65e26f411cfb734d95fbdfda40a7bc3837da32f83c2ca2c1997244ef9345b7ff2a9119a97440e6b8cf56635515a6e4b5682bf162316597415dc77022a02a51ff4a07f5f5117cdab042330bb1df60b121bc12ab9d1d55691fb132ae74c2a3ec77d23ac015e4f0ed0eb4e696ea6a8e3d984a42d57b3b56a17502f3bca41c6edd6c2fc7b371fc13ecb993f669280a5a4731400ea2ed84cf841764747a588b8f151b5b89043bdfad366cc9058e2c31e72d713a7beaf71ad45d8e405ebcdb71caf23fb678be3c0ac8f67e2a63403585de470904174f0d2d7f5081605fde56f87edec44f4785450bfe451cf6c1902783bc2cd6b969d5fca4daf815a30294af447fc29d56b73cf235053eb10839a2e058bbd9b381d593ba71065c104558c05ed4330f0e6ecd687a450e75d776160afefea635a31b5f81b1d90aa584fae2dcaf85b6fa117757a3ba8eb299df26193cc6f688bf7cec69a33a50a0d7bad1a1761da4f27deaeb641f94512a66c6dbb2109c2cc08f4808f07c7b3cbbd16742fe91a9151b5224960e0d775563b72886cabf36892a8656f0e4b73b9617805e8bc0fd2242bfbfb82594ee5bd18766cd91df01f4430462d3a03a587214278d1f63a1f8f8c77c4acaf0a2ba033698d4797f1cecf2b9369e0d32ee49bebb8cff2aa0f0f6e99b9be5ee4d9645022fa9dd9f52903baa6bca825a77f1058a091fa16ffcca30f471f398731788e9b0addebe458515aa3d194a29ea89ecbe586b4a29e70314a263c2831cf46c7f4eeb0c6c93c711d74475c53c1f29a09299f40a05934641f348a6125ba87c93b883f866acc5db3dddafd6763795493d1af4595741c77c40a91d8580efae8e53bfa4087da2384ae8313d83af1eb33237ef4791ec88af679d54838bb9b592a687cb55339dd13f0b6d6a1072875d15a7cb98774eaa591549b8b22e8b39c38204e201f2080bf2c48db333e4b933233997a4e8cc72b86fc0b94caf74b746291e5a98d746add911a21d591460b6fc89fb8a7b7c5fc040aee9a108b9013db4558016e9ebb43e6504943be16cf232b10d23898ff4e77500bef52a372e2d10cb2e8c3fb98bea1f62635ded14d1470166a93e4390eff8417ed220d456f4ae0f56a221828db94335a39fcb44dd484c00e9893f60bf513afeb360861d71d1b6d5fbc8f1ebbff29570d62d64e0f91053c085c7fa527776267031a9c6b50dd67dd59854ed52d348c208c212248975a6e8224d67203206f1b31cec6c3d76f82c81edceb32bd51856abed41272a4d11949305bdd952c581af3b1df4f0816fd58ebe7fcafa9b6');


--
-- Data for Name: project_members; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.project_members VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-448d-73b1-9223-e31f99be507b', 'admin', '2026-12-27 06:21:28.512205+00');
INSERT INTO public.project_members VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'member', '2026-12-27 06:21:28.531527+00');
INSERT INTO public.project_members VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4657-76f5-84c6-80f4ae94143b', 'viewer', '2026-12-27 06:21:28.536206+00');


--
-- Data for Name: projects; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.projects VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'OXI', 'Project OXI', '', '01a2b629-448d-73b1-9223-e31f99be507b', 'private', NULL, NULL, false, '2026-12-27 06:21:28.512205+00', '2026-12-27 06:21:28.662587+00', 5, '01a2b629-448d-73b1-9223-e31f99be507b', true);


--
-- Data for Name: recent_issues; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: saml_assertion_ids; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: saved_filter_stars; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.saved_filter_stars VALUES ('01a2b629-4571-72e3-bbb2-965ffc2efe11', '01a2b629-48f7-76b2-82b9-1c6b6a9d17da', '2026-12-27 06:21:28.726073+00');


--
-- Data for Name: saved_filters; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.saved_filters VALUES ('01a2b629-48f7-76b2-82b9-1c6b6a9d17da', '01a2b629-448d-73b1-9223-e31f99be507b', 'OXI hot', '', 'project = OXI AND priority = highest', 'project', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '2026-12-27 06:21:28.716905+00', '2026-12-27 06:21:28.716905+00', 0, NULL, '\xb5fed03fe4f86f7c098bd9404c1933d7f42fa13bda7ccf9ff5b2d3cdfdffde58', 'oxi hot');
INSERT INTO public.saved_filters VALUES ('01a2b629-4905-7096-897b-65ce2788913d', '01a2b629-4571-72e3-bbb2-965ffc2efe11', 'OXI mine', '', 'priority = high', 'private', NULL, '2026-12-27 06:21:28.730501+00', '2026-12-27 06:21:28.730501+00', 0, NULL, '\x992f77baa3cb2cc900f8a8a09738f67884fd12e2f10ef164f06d99b7b9c68e05', 'oxi mine');


--
-- Data for Name: sessions; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: sprint_issues; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.sprint_issues VALUES ('01a2b629-485a-779d-a096-54977979f30d', '01a2b629-48d8-7185-8d07-3b2bd2087675', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '2026-12-27 06:21:28.693897+00');
INSERT INTO public.sprint_issues VALUES ('01a2b629-486b-77c2-8907-4d0bbec32e91', '01a2b629-48d8-7185-8d07-3b2bd2087675', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', '2026-12-27 06:21:28.693897+00');


--
-- Data for Name: sprints; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.sprints VALUES ('01a2b629-48d8-7185-8d07-3b2bd2087675', '01a2b629-48ca-7773-95b2-b09571a0958d', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 1, 'Sprint 1', 'Ship the card form', 'active', '2026-12-27', '2027-03-01', '2026-12-27 06:21:28.713424+00', NULL, 2, 3.5, NULL, NULL, NULL, NULL, NULL, '01a2b629-448d-73b1-9223-e31f99be507b', '2026-12-27 06:21:28.683829+00', '2026-12-27 06:21:28.708411+00');


--
-- Data for Name: sso_flows; Type: TABLE DATA; Schema: public; Owner: -
--



--
-- Data for Name: statuses; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.statuses VALUES ('01a2b629-4836-779b-8ff4-f113a24a1530', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'To Do', 'todo', '#64748b', 0, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.statuses VALUES ('01a2b629-4837-7514-b566-98e026c15dcc', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'In Progress', 'in_progress', '#3b82f6', 1, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.statuses VALUES ('01a2b629-4837-7514-b566-98e152472fdc', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'In Review', 'in_progress', '#a855f7', 2, '2026-12-27 06:21:28.512205+00');
INSERT INTO public.statuses VALUES ('01a2b629-4837-7514-b566-98e237240900', '01a2b629-482e-7358-bbc7-bd4f4c8368ba', 'Done', 'done', '#22c55e', 3, '2026-12-27 06:21:28.512205+00');


--
-- Data for Name: users; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.users VALUES ('01a2b629-43a2-7146-87e8-637b16a22bf1', '$argon2id$v=19$m=19456,t=2,p=1$hJ5+0U+KE/Euvn40hvo00Q$dMrxDjfer2pr/Mz8mapRdSEFHNHBTAp75/d4h3ed+Ig', 'local', true, true, '{}', '2026-12-27 06:21:27.580541+00', '2026-12-27 06:21:27.580541+00', NULL, false, '\x01a04e631134ae28a7a00df7c0672053a31e94045e5fd14dd733deb58c86320f82c34af09692233b986dbd7621598a45f491a893bda4613bd8', '\x96454922677cce875b4fad36ff642770a4b3d2264efc44db4ae4cf06465e0857', NULL, NULL, NULL, '\x013640cf6ba28aee283069fd4cc5756c78aab485c9f1a8b8d1cbcbd725ef376c0cb2401bfe242d96f3fd33a558', '\x89bead7e94f513aac62ddff47e833bea80c8765e443f2ebc5ca04f32da8efda9', '\x01783ae869453f3bf9932a18c2b3b51055e4470b322502b9efb8bb1d063a34a2fe38d1a67253d254935b5b95ef', NULL, NULL);
INSERT INTO public.users VALUES ('01a2b629-448d-73b1-9223-e31f99be507b', '$argon2id$v=19$m=19456,t=2,p=1$7XyTkJmgzAlyfQRL9MGmUg$DuXA0yRhHxRtlduIuBZE8+3sbXuU/TQV5db5TDuqFyc', 'local', false, true, '{}', '2026-12-27 06:21:27.811738+00', '2026-12-27 06:21:27.811738+00', NULL, false, '\x01904e61ac3015bd471707e5b3eee780760f01c29c9188aa6772710bb39631e7d8e70309a21abc4b1b66146fab368805ce580cb22a3541ab8997bd823465', '\xb0ca57642e42109bb89a83e94f4e5779058be5e3121774654ff456cb59d071e5', NULL, NULL, NULL, '\x01671798c9a36fd10c63aaee1317e00eef12d45268167a24e6e6ac3d409ff644dbb7926b9a872facef99308f2afb7966c41d', '\xbcbc23c01d80317dbf0867038ebef34a147aeebf0448ca74bcd84ba5399e3c2d', '\x01421d5265cb20132a04f9ea9d03fbddbcef4317a61ef63620267903d5895b50d299a42da0d9c39b5b2658bebc07968fc456', NULL, NULL);
INSERT INTO public.users VALUES ('01a2b629-4571-72e3-bbb2-965ffc2efe11', '$argon2id$v=19$m=19456,t=2,p=1$nzA+IJZ/f++yQeslRI+rvg$+6uBKcxdlmH/8/ddbWubrBnuWzwpIWPJZVLlQa2VL5c', 'local', false, true, '{}', '2026-12-27 06:21:28.040833+00', '2026-12-27 06:21:28.040833+00', NULL, false, '\x019288b0880cb3ad50974c9f994616217b10ff310b5ff6a563a7127dcdc8cfbff5a24cf93131d6aae1b720411862001f5ac90444b12815f5904da8fc88d1a5', '\x6102bcf993075a9f6adec6b0bfc44c6e29203093668570567e2aef1145cd0d26', NULL, NULL, NULL, '\x01e580b089ced0e17007f4e365012bb0785ea7bf0360ed8f9572fe685d2f7e7f9eb84a2316c615b03ad068e925013ddc68d9d9', '\x2e7024912833b6ea5a51fd294b18ee146e4b6f3b9212a047f033e2da1b905e7e', '\x01bdb1def744484d2bc1e8dfaa69a76e9ec09c231313b28669075b3b85400b46cae5c8535966ab3d0d8a5c04361fe3c94d234f', NULL, NULL);
INSERT INTO public.users VALUES ('01a2b629-4657-76f5-84c6-80f4ae94143b', '$argon2id$v=19$m=19456,t=2,p=1$BMq9jclFbNWZ+UkkzkewNQ$3aCg3OMfhTh7xC7xyvCKhQmkbVBVjPQA7dH2Y3ekwPM', 'local', false, true, '{}', '2026-12-27 06:21:28.271549+00', '2026-12-27 06:21:28.271549+00', NULL, false, '\x0161855fab61e692792448821fa7e5f716ce552942ed2ce571a5a575fcf2ce4e83f9383aa99aa4b012c94f9e4331b95089ba8af408082213ff6b3f7a7902ba', '\x8efc7b2a69581204daddd11d0b32491bf85294ab8be8c0f5deb22fd728ce44e0', NULL, NULL, NULL, '\x01e584e2023401d2158381d6b37081ba99f5bec82e1149d02248bcb40b750943a60a5fa394018604c488faee6169f0a105a0c7', '\xeffcf6ace8f6ac6515b33168532f3f67c597096bd3a2f5d631ce72ae17daf74b', '\x01d0541788a3c266bef9e2670f81be2a42146bb98310c2c51fdf06d6b5d8d1816c933755088c1d968056b1086cedc42e69c283', NULL, NULL);
INSERT INTO public.users VALUES ('01a2b629-473d-76aa-8363-e745f79814c0', '$argon2id$v=19$m=19456,t=2,p=1$IjdMiRUCLxrji2AXgRNQ3A$luhLg4h71YXxaAL8x/zl7qT97NBnEbCtNFXO5lmsPkQ', 'local', false, true, '{}', '2026-12-27 06:21:28.499927+00', '2026-12-27 06:21:28.499927+00', NULL, false, '\x01c4451ad1f481d52b9028efaf8c59e28a87f7b7d73f30f670b2f709045081c6b51c778addf186e2eecb7bcc5b4038be81af14c40259f1c45186520cf425b029c5', '\x4c583ed37608fb29bb43d80077ce09eb17b3f51d981ca39e8e53ac13bb1f0535', NULL, NULL, NULL, '\x01777633a39864da8c336b2d4670339d502111b356116c6f21ded2d65c4e2646b4ca6a25438c018e551b526e2ba0f68fc6116bea22', '\x99d12642e3dd005957b5b07e627a4744ce0e1b5873be04ceb235ce33fee2a92c', '\x01629f49cc56ffe8cc51faf73dbb7f2e55e195ef321b2e51bf33e955d8531875533d487608b793853a5f1349abdaa1e0a460caa2a6', NULL, NULL);


--
-- Data for Name: workflow_transitions; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.workflow_transitions VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4837-7514-b566-98e026c15dcc', '01a2b629-4837-7514-b566-98e237240900');
INSERT INTO public.workflow_transitions VALUES ('01a2b629-482e-7358-bbc7-bd4f4c8368ba', '01a2b629-4836-779b-8ff4-f113a24a1530', '01a2b629-4837-7514-b566-98e026c15dcc');


--
-- Name: audit_log_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.audit_log_id_seq', 12, true);


--
-- Name: email_settings_version_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.email_settings_version_seq', 1, false);


--
-- Name: issue_history_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.issue_history_id_seq', 11, true);


--
-- Name: login_attempts_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.login_attempts_id_seq', 1, false);


--
-- Name: _sqlx_migrations _sqlx_migrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public._sqlx_migrations
    ADD CONSTRAINT _sqlx_migrations_pkey PRIMARY KEY (version);


--
-- Name: api_token_expiry_warnings api_token_expiry_warnings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_token_expiry_warnings
    ADD CONSTRAINT api_token_expiry_warnings_pkey PRIMARY KEY (token_id, expires_at);


--
-- Name: api_token_warning_emails api_token_warning_emails_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_token_warning_emails
    ADD CONSTRAINT api_token_warning_emails_pkey PRIMARY KEY (user_id);


--
-- Name: api_tokens api_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_tokens
    ADD CONSTRAINT api_tokens_pkey PRIMARY KEY (id);


--
-- Name: api_tokens api_tokens_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_tokens
    ADD CONSTRAINT api_tokens_token_hash_key UNIQUE (token_hash);


--
-- Name: audit_log audit_log_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.audit_log
    ADD CONSTRAINT audit_log_pkey PRIMARY KEY (id);


--
-- Name: auth_providers auth_providers_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.auth_providers
    ADD CONSTRAINT auth_providers_pkey PRIMARY KEY (id);


--
-- Name: auth_settings auth_settings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.auth_settings
    ADD CONSTRAINT auth_settings_pkey PRIMARY KEY (singleton);


--
-- Name: board_column_statuses board_column_statuses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_column_statuses
    ADD CONSTRAINT board_column_statuses_pkey PRIMARY KEY (board_id, status_id);


--
-- Name: board_columns board_columns_board_id_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_columns
    ADD CONSTRAINT board_columns_board_id_id_key UNIQUE (board_id, id);


--
-- Name: board_columns board_columns_board_id_position_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_columns
    ADD CONSTRAINT board_columns_board_id_position_key UNIQUE (board_id, "position") DEFERRABLE INITIALLY DEFERRED;


--
-- Name: board_columns board_columns_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_columns
    ADD CONSTRAINT board_columns_pkey PRIMARY KEY (id);


--
-- Name: board_ranks board_ranks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_ranks
    ADD CONSTRAINT board_ranks_pkey PRIMARY KEY (board_id, issue_id);


--
-- Name: board_ranks board_ranks_rank_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_ranks
    ADD CONSTRAINT board_ranks_rank_key UNIQUE (board_id, rank) DEFERRABLE;


--
-- Name: boards boards_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.boards
    ADD CONSTRAINT boards_pkey PRIMARY KEY (id);


--
-- Name: boards boards_project_id_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.boards
    ADD CONSTRAINT boards_project_id_id_key UNIQUE (project_id, id);


--
-- Name: comments comments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_pkey PRIMARY KEY (id);


--
-- Name: email_settings email_settings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_settings
    ADD CONSTRAINT email_settings_pkey PRIMARY KEY (id);


--
-- Name: email_settings email_settings_singleton_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_settings
    ADD CONSTRAINT email_settings_singleton_key UNIQUE (singleton);


--
-- Name: instance_key_check instance_key_check_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_key_check
    ADD CONSTRAINT instance_key_check_pkey PRIMARY KEY (id);


--
-- Name: instance_settings instance_settings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_settings
    ADD CONSTRAINT instance_settings_pkey PRIMARY KEY (id);


--
-- Name: invitations invitations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_pkey PRIMARY KEY (id);


--
-- Name: invitations invitations_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_token_hash_key UNIQUE (token_hash);


--
-- Name: issue_history issue_history_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_history
    ADD CONSTRAINT issue_history_pkey PRIMARY KEY (id);


--
-- Name: issue_links issue_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_links
    ADD CONSTRAINT issue_links_pkey PRIMARY KEY (id);


--
-- Name: issue_links issue_links_source_id_target_id_kind_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_links
    ADD CONSTRAINT issue_links_source_id_target_id_kind_key UNIQUE (source_id, target_id, kind);


--
-- Name: issue_types issue_types_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_types
    ADD CONSTRAINT issue_types_pkey PRIMARY KEY (id);


--
-- Name: issue_types issue_types_project_id_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_types
    ADD CONSTRAINT issue_types_project_id_id_key UNIQUE (project_id, id);


--
-- Name: issue_watchers issue_watchers_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_watchers
    ADD CONSTRAINT issue_watchers_pkey PRIMARY KEY (issue_id, user_id);


--
-- Name: issues issues_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_pkey PRIMARY KEY (id);


--
-- Name: issues issues_project_id_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_id_key UNIQUE (project_id, id);


--
-- Name: issues issues_project_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_number_key UNIQUE (project_id, number);


--
-- Name: issues issues_rank_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_rank_key UNIQUE (project_id, rank) DEFERRABLE;


--
-- Name: jobs jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (id);


--
-- Name: login_attempts login_attempts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.login_attempts
    ADD CONSTRAINT login_attempts_pkey PRIMARY KEY (id);


--
-- Name: notification_events notification_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notification_events
    ADD CONSTRAINT notification_events_pkey PRIMARY KEY (id);


--
-- Name: notification_settings notification_settings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notification_settings
    ADD CONSTRAINT notification_settings_pkey PRIMARY KEY (user_id);


--
-- Name: notifications notifications_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_pkey PRIMARY KEY (id);


--
-- Name: oidc_used_states oidc_used_states_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_used_states
    ADD CONSTRAINT oidc_used_states_pkey PRIMARY KEY (state_hash);


--
-- Name: pi_value_aliases pi_value_aliases_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pi_value_aliases
    ADD CONSTRAINT pi_value_aliases_pkey PRIMARY KEY (alias_bidx, value_id);


--
-- Name: pi_values pi_values_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pi_values
    ADD CONSTRAINT pi_values_pkey PRIMARY KEY (id);


--
-- Name: portability_archives portability_archives_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.portability_archives
    ADD CONSTRAINT portability_archives_pkey PRIMARY KEY (id);


--
-- Name: portability_chunks portability_chunks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.portability_chunks
    ADD CONSTRAINT portability_chunks_pkey PRIMARY KEY (archive_id, seq);


--
-- Name: project_members project_members_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_members
    ADD CONSTRAINT project_members_pkey PRIMARY KEY (project_id, user_id);


--
-- Name: projects projects_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT projects_pkey PRIMARY KEY (id);


--
-- Name: recent_issues recent_issues_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.recent_issues
    ADD CONSTRAINT recent_issues_pkey PRIMARY KEY (user_id, issue_id);


--
-- Name: saml_assertion_ids saml_assertion_ids_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saml_assertion_ids
    ADD CONSTRAINT saml_assertion_ids_pkey PRIMARY KEY (provider_id, assertion_id);


--
-- Name: saved_filter_stars saved_filter_stars_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filter_stars
    ADD CONSTRAINT saved_filter_stars_pkey PRIMARY KEY (user_id, filter_id);


--
-- Name: saved_filters saved_filters_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filters
    ADD CONSTRAINT saved_filters_pkey PRIMARY KEY (id);


--
-- Name: sessions sessions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (token_hash);


--
-- Name: sprint_issues sprint_issues_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprint_issues
    ADD CONSTRAINT sprint_issues_pkey PRIMARY KEY (issue_id);


--
-- Name: sprints sprints_board_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprints
    ADD CONSTRAINT sprints_board_id_number_key UNIQUE (board_id, number);


--
-- Name: sprints sprints_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprints
    ADD CONSTRAINT sprints_pkey PRIMARY KEY (id);


--
-- Name: sso_flows sso_flows_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sso_flows
    ADD CONSTRAINT sso_flows_pkey PRIMARY KEY (id);


--
-- Name: sso_flows sso_flows_state_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sso_flows
    ADD CONSTRAINT sso_flows_state_hash_key UNIQUE (state_hash);


--
-- Name: statuses statuses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT statuses_pkey PRIMARY KEY (id);


--
-- Name: statuses statuses_project_id_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT statuses_project_id_id_key UNIQUE (project_id, id);


--
-- Name: users users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);


--
-- Name: workflow_transitions workflow_transitions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_transitions
    ADD CONSTRAINT workflow_transitions_pkey PRIMARY KEY (from_status_id, to_status_id);


--
-- Name: api_tokens_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX api_tokens_expires_idx ON public.api_tokens USING btree (expires_at) WHERE (revoked_at IS NULL);


--
-- Name: api_tokens_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX api_tokens_user_idx ON public.api_tokens USING btree (user_id);


--
-- Name: audit_log_action_prefix_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_action_prefix_idx ON public.audit_log USING btree (action text_pattern_ops);


--
-- Name: audit_log_actor_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_actor_idx ON public.audit_log USING btree (actor_id, id DESC) WHERE (actor_id IS NOT NULL);


--
-- Name: audit_log_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_at_idx ON public.audit_log USING btree (at DESC);


--
-- Name: audit_log_login_failed_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_login_failed_idx ON public.audit_log USING btree (target_id, at DESC) WHERE (action = 'auth.login_failed'::text);


--
-- Name: audit_log_project_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_project_idx ON public.audit_log USING btree (project_id, at DESC);


--
-- Name: audit_log_target_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_log_target_idx ON public.audit_log USING btree (target_type, target_id);


--
-- Name: auth_providers_name_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX auth_providers_name_key ON public.auth_providers USING btree (lower(name));


--
-- Name: board_column_statuses_project_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX board_column_statuses_project_status_idx ON public.board_column_statuses USING btree (project_id, status_id);


--
-- Name: board_column_statuses_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX board_column_statuses_status_idx ON public.board_column_statuses USING btree (status_id);


--
-- Name: board_ranks_issue_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX board_ranks_issue_idx ON public.board_ranks USING btree (issue_id);


--
-- Name: boards_project_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX boards_project_idx ON public.boards USING btree (project_id, created_at, id);


--
-- Name: comments_issue_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX comments_issue_idx ON public.comments USING btree (issue_id, created_at, id);


--
-- Name: invitations_created_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX invitations_created_idx ON public.invitations USING btree (created_at DESC, id DESC);


--
-- Name: invitations_email_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX invitations_email_idx ON public.invitations USING btree (email_bidx);


--
-- Name: invitations_open_email_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX invitations_open_email_key ON public.invitations USING btree (email_bidx) WHERE ((accepted_at IS NULL) AND (revoked_at IS NULL));


--
-- Name: invitations_send_job_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX invitations_send_job_idx ON public.invitations USING btree (send_job_id);


--
-- Name: issue_history_issue_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_history_issue_idx ON public.issue_history USING btree (issue_id, at, id);


--
-- Name: issue_history_sprint_new_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_history_sprint_new_idx ON public.issue_history USING btree (((new_value ->> 'id'::text))) WHERE (field = 'sprint'::text);


--
-- Name: issue_history_sprint_old_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_history_sprint_old_idx ON public.issue_history USING btree (((old_value ->> 'id'::text))) WHERE (field = 'sprint'::text);


--
-- Name: issue_links_relates_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX issue_links_relates_key ON public.issue_links USING btree (LEAST(source_id, target_id), GREATEST(source_id, target_id)) WHERE (kind = 'relates'::text);


--
-- Name: issue_links_target_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_links_target_idx ON public.issue_links USING btree (target_id);


--
-- Name: issue_types_name_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX issue_types_name_key ON public.issue_types USING btree (project_id, lower(name));


--
-- Name: issue_watchers_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_watchers_user_idx ON public.issue_watchers USING btree (user_id);


--
-- Name: issues_assignee_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_assignee_idx ON public.issues USING btree (assignee_id);


--
-- Name: issues_created_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_created_idx ON public.issues USING btree (project_id, created_at DESC, id DESC);


--
-- Name: issues_description_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_description_trgm_idx ON public.issues USING gin (description public.gin_trgm_ops);


--
-- Name: issues_labels_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_labels_idx ON public.issues USING gin (labels);


--
-- Name: issues_parent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_parent_idx ON public.issues USING btree (parent_id);


--
-- Name: issues_reporter_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_reporter_idx ON public.issues USING btree (reporter_id);


--
-- Name: issues_search_created_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_search_created_idx ON public.issues USING btree (created_at DESC, id);


--
-- Name: issues_search_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_search_updated_idx ON public.issues USING btree (updated_at DESC, id);


--
-- Name: issues_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_status_idx ON public.issues USING btree (project_id, status_id);


--
-- Name: issues_summary_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_summary_trgm_idx ON public.issues USING gin (summary public.gin_trgm_ops);


--
-- Name: issues_type_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_type_idx ON public.issues USING btree (project_id, type_id);


--
-- Name: issues_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_updated_idx ON public.issues USING btree (project_id, updated_at DESC, id DESC);


--
-- Name: jobs_claim_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX jobs_claim_idx ON public.jobs USING btree (run_at) WHERE (status = 'queued'::text);


--
-- Name: jobs_created_by_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX jobs_created_by_idx ON public.jobs USING btree (created_by, created_at DESC);


--
-- Name: jobs_status_kind_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX jobs_status_kind_idx ON public.jobs USING btree (status, kind, created_at DESC);


--
-- Name: login_attempts_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX login_attempts_at_idx ON public.login_attempts USING btree (at);


--
-- Name: login_attempts_ip_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX login_attempts_ip_idx ON public.login_attempts USING btree (kind, ip, at) WHERE (ip IS NOT NULL);


--
-- Name: login_attempts_username_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX login_attempts_username_idx ON public.login_attempts USING btree (kind, key, at);


--
-- Name: notifications_inbox_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX notifications_inbox_idx ON public.notifications USING btree (user_id, updated_at DESC, id DESC);


--
-- Name: notifications_issue_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX notifications_issue_idx ON public.notifications USING btree (issue_id);


--
-- Name: notifications_unread_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX notifications_unread_key ON public.notifications USING btree (user_id, issue_id, actor_id) WHERE (read_at IS NULL);


--
-- Name: oidc_used_states_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX oidc_used_states_expires_idx ON public.oidc_used_states USING btree (expires_at);


--
-- Name: pi_value_aliases_value_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pi_value_aliases_value_idx ON public.pi_value_aliases USING btree (value_id);


--
-- Name: pi_values_bidx_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pi_values_bidx_idx ON public.pi_values USING btree (value_bidx, project_id);


--
-- Name: pi_values_owner_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pi_values_owner_idx ON public.pi_values USING btree (owner_table, owner_id, owner_column);


--
-- Name: pi_values_project_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pi_values_project_idx ON public.pi_values USING btree (project_id) WHERE (project_id IS NOT NULL);


--
-- Name: portability_archives_creator_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX portability_archives_creator_idx ON public.portability_archives USING btree (created_by, created_at DESC);


--
-- Name: portability_archives_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX portability_archives_expires_idx ON public.portability_archives USING btree (expires_at);


--
-- Name: project_members_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX project_members_user_idx ON public.project_members USING btree (user_id);


--
-- Name: projects_key_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX projects_key_key ON public.projects USING btree (key);


--
-- Name: recent_issues_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX recent_issues_user_idx ON public.recent_issues USING btree (user_id, viewed_at DESC);


--
-- Name: saml_assertion_ids_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX saml_assertion_ids_expires_idx ON public.saml_assertion_ids USING btree (expires_at);


--
-- Name: saved_filter_stars_filter_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX saved_filter_stars_filter_idx ON public.saved_filter_stars USING btree (filter_id);


--
-- Name: saved_filters_owner_name_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX saved_filters_owner_name_key ON public.saved_filters USING btree (owner_id, name_bidx);


--
-- Name: saved_filters_project_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX saved_filters_project_idx ON public.saved_filters USING btree (project_id) WHERE (project_id IS NOT NULL);


--
-- Name: saved_filters_public_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX saved_filters_public_idx ON public.saved_filters USING btree (name_sort, id) WHERE (visibility = 'public'::text);


--
-- Name: sessions_created_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sessions_created_idx ON public.sessions USING btree (created_at DESC, id DESC);


--
-- Name: sessions_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sessions_expires_idx ON public.sessions USING btree (expires_at);


--
-- Name: sessions_id_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX sessions_id_key ON public.sessions USING btree (id);


--
-- Name: sessions_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sessions_user_idx ON public.sessions USING btree (user_id);


--
-- Name: sprint_issues_sprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sprint_issues_sprint_idx ON public.sprint_issues USING btree (sprint_id);


--
-- Name: sprints_board_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sprints_board_idx ON public.sprints USING btree (board_id, state, number);


--
-- Name: sprints_project_state_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sprints_project_state_idx ON public.sprints USING btree (project_id, state);


--
-- Name: sso_flows_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sso_flows_expires_idx ON public.sso_flows USING btree (expires_at);


--
-- Name: statuses_name_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX statuses_name_key ON public.statuses USING btree (project_id, lower(name));


--
-- Name: users_email_bidx_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX users_email_bidx_key ON public.users USING btree (email_bidx) WHERE (email_bidx IS NOT NULL);


--
-- Name: users_external_bidx_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX users_external_bidx_key ON public.users USING btree (auth_source, external_id_bidx) WHERE (external_id_bidx IS NOT NULL);


--
-- Name: users_external_provider_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX users_external_provider_idx ON public.users USING btree (external_provider_id) WHERE (external_provider_id IS NOT NULL);


--
-- Name: users_username_bidx_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX users_username_bidx_key ON public.users USING btree (username_bidx) WHERE (username_bidx IS NOT NULL);


--
-- Name: workflow_transitions_project_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_transitions_project_idx ON public.workflow_transitions USING btree (project_id);


--
-- Name: api_tokens pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.api_tokens REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: boards pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.boards REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: comments pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.comments REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: issue_history pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.issue_history REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: issues pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.issues REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: projects pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.projects REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: saved_filters pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.saved_filters REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: sprints pi_owned_delete; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER pi_owned_delete AFTER DELETE ON public.sprints REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION public.pi_delete_owned();


--
-- Name: api_token_expiry_warnings api_token_expiry_warnings_token_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_token_expiry_warnings
    ADD CONSTRAINT api_token_expiry_warnings_token_id_fkey FOREIGN KEY (token_id) REFERENCES public.api_tokens(id) ON DELETE CASCADE;


--
-- Name: api_token_warning_emails api_token_warning_emails_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_token_warning_emails
    ADD CONSTRAINT api_token_warning_emails_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: api_tokens api_tokens_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.api_tokens
    ADD CONSTRAINT api_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: audit_log audit_log_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.audit_log
    ADD CONSTRAINT audit_log_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: audit_log audit_log_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.audit_log
    ADD CONSTRAINT audit_log_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: board_column_statuses board_column_statuses_board_id_column_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_column_statuses
    ADD CONSTRAINT board_column_statuses_board_id_column_id_fkey FOREIGN KEY (board_id, column_id) REFERENCES public.board_columns(board_id, id) ON DELETE CASCADE;


--
-- Name: board_column_statuses board_column_statuses_project_id_board_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_column_statuses
    ADD CONSTRAINT board_column_statuses_project_id_board_id_fkey FOREIGN KEY (project_id, board_id) REFERENCES public.boards(project_id, id) ON DELETE CASCADE;


--
-- Name: board_column_statuses board_column_statuses_project_id_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_column_statuses
    ADD CONSTRAINT board_column_statuses_project_id_status_id_fkey FOREIGN KEY (project_id, status_id) REFERENCES public.statuses(project_id, id) ON DELETE CASCADE;


--
-- Name: board_columns board_columns_board_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_columns
    ADD CONSTRAINT board_columns_board_id_fkey FOREIGN KEY (board_id) REFERENCES public.boards(id) ON DELETE CASCADE;


--
-- Name: board_ranks board_ranks_board_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_ranks
    ADD CONSTRAINT board_ranks_board_id_fkey FOREIGN KEY (board_id) REFERENCES public.boards(id) ON DELETE CASCADE;


--
-- Name: board_ranks board_ranks_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.board_ranks
    ADD CONSTRAINT board_ranks_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: boards boards_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.boards
    ADD CONSTRAINT boards_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: boards boards_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.boards
    ADD CONSTRAINT boards_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: comments comments_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: comments comments_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: email_settings email_settings_updated_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_settings
    ADD CONSTRAINT email_settings_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: instance_settings instance_settings_updated_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_settings
    ADD CONSTRAINT instance_settings_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: invitations invitations_accepted_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_accepted_user_id_fkey FOREIGN KEY (accepted_user_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: invitations invitations_invited_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_invited_by_fkey FOREIGN KEY (invited_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: invitations invitations_send_job_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_send_job_id_fkey FOREIGN KEY (send_job_id) REFERENCES public.jobs(id) ON DELETE SET NULL;


--
-- Name: issue_history issue_history_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_history
    ADD CONSTRAINT issue_history_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: issue_history issue_history_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_history
    ADD CONSTRAINT issue_history_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_links issue_links_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_links
    ADD CONSTRAINT issue_links_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: issue_links issue_links_source_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_links
    ADD CONSTRAINT issue_links_source_id_fkey FOREIGN KEY (source_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_links issue_links_target_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_links
    ADD CONSTRAINT issue_links_target_id_fkey FOREIGN KEY (target_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_types issue_types_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_types
    ADD CONSTRAINT issue_types_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: issue_watchers issue_watchers_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_watchers
    ADD CONSTRAINT issue_watchers_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_watchers issue_watchers_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_watchers
    ADD CONSTRAINT issue_watchers_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: issues issues_assignee_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_assignee_id_fkey FOREIGN KEY (assignee_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: issues issues_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: issues issues_project_id_parent_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_parent_id_fkey FOREIGN KEY (project_id, parent_id) REFERENCES public.issues(project_id, id) ON DELETE SET NULL (parent_id);


--
-- Name: issues issues_project_id_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_status_id_fkey FOREIGN KEY (project_id, status_id) REFERENCES public.statuses(project_id, id);


--
-- Name: issues issues_project_id_type_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_project_id_type_id_fkey FOREIGN KEY (project_id, type_id) REFERENCES public.issue_types(project_id, id);


--
-- Name: issues issues_reporter_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_reporter_id_fkey FOREIGN KEY (reporter_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: jobs jobs_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: notification_settings notification_settings_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notification_settings
    ADD CONSTRAINT notification_settings_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: notifications notifications_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: notifications notifications_comment_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_comment_id_fkey FOREIGN KEY (comment_id) REFERENCES public.comments(id) ON DELETE SET NULL;


--
-- Name: notifications notifications_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: notifications notifications_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: notifications notifications_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: pi_value_aliases pi_value_aliases_value_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pi_value_aliases
    ADD CONSTRAINT pi_value_aliases_value_id_fkey FOREIGN KEY (value_id) REFERENCES public.pi_values(id) ON DELETE CASCADE;


--
-- Name: pi_values pi_values_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pi_values
    ADD CONSTRAINT pi_values_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED;


--
-- Name: portability_archives portability_archives_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.portability_archives
    ADD CONSTRAINT portability_archives_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: portability_chunks portability_chunks_archive_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.portability_chunks
    ADD CONSTRAINT portability_chunks_archive_id_fkey FOREIGN KEY (archive_id) REFERENCES public.portability_archives(id) ON DELETE CASCADE;


--
-- Name: project_members project_members_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_members
    ADD CONSTRAINT project_members_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: project_members project_members_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_members
    ADD CONSTRAINT project_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: projects projects_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT projects_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: projects projects_lead_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT projects_lead_id_fkey FOREIGN KEY (lead_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: recent_issues recent_issues_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.recent_issues
    ADD CONSTRAINT recent_issues_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: recent_issues recent_issues_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.recent_issues
    ADD CONSTRAINT recent_issues_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: saml_assertion_ids saml_assertion_ids_provider_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saml_assertion_ids
    ADD CONSTRAINT saml_assertion_ids_provider_id_fkey FOREIGN KEY (provider_id) REFERENCES public.auth_providers(id) ON DELETE CASCADE;


--
-- Name: saved_filter_stars saved_filter_stars_filter_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filter_stars
    ADD CONSTRAINT saved_filter_stars_filter_id_fkey FOREIGN KEY (filter_id) REFERENCES public.saved_filters(id) ON DELETE CASCADE;


--
-- Name: saved_filter_stars saved_filter_stars_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filter_stars
    ADD CONSTRAINT saved_filter_stars_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: saved_filters saved_filters_owner_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filters
    ADD CONSTRAINT saved_filters_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: saved_filters saved_filters_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.saved_filters
    ADD CONSTRAINT saved_filters_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE SET NULL;


--
-- Name: sessions sessions_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: sprint_issues sprint_issues_project_id_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprint_issues
    ADD CONSTRAINT sprint_issues_project_id_issue_id_fkey FOREIGN KEY (project_id, issue_id) REFERENCES public.issues(project_id, id) ON DELETE CASCADE;


--
-- Name: sprint_issues sprint_issues_sprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprint_issues
    ADD CONSTRAINT sprint_issues_sprint_id_fkey FOREIGN KEY (sprint_id) REFERENCES public.sprints(id) ON DELETE CASCADE;


--
-- Name: sprints sprints_board_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprints
    ADD CONSTRAINT sprints_board_id_fkey FOREIGN KEY (board_id) REFERENCES public.boards(id) ON DELETE CASCADE;


--
-- Name: sprints sprints_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprints
    ADD CONSTRAINT sprints_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: sprints sprints_project_id_board_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sprints
    ADD CONSTRAINT sprints_project_id_board_id_fkey FOREIGN KEY (project_id, board_id) REFERENCES public.boards(project_id, id) ON DELETE CASCADE;


--
-- Name: sso_flows sso_flows_provider_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sso_flows
    ADD CONSTRAINT sso_flows_provider_id_fkey FOREIGN KEY (provider_id) REFERENCES public.auth_providers(id) ON DELETE CASCADE;


--
-- Name: sso_flows sso_flows_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sso_flows
    ADD CONSTRAINT sso_flows_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: statuses statuses_project_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT statuses_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.projects(id) ON DELETE CASCADE;


--
-- Name: workflow_transitions workflow_transitions_project_id_from_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_transitions
    ADD CONSTRAINT workflow_transitions_project_id_from_status_id_fkey FOREIGN KEY (project_id, from_status_id) REFERENCES public.statuses(project_id, id) ON DELETE CASCADE;


--
-- Name: workflow_transitions workflow_transitions_project_id_to_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_transitions
    ADD CONSTRAINT workflow_transitions_project_id_to_status_id_fkey FOREIGN KEY (project_id, to_status_id) REFERENCES public.statuses(project_id, id) ON DELETE CASCADE;


--
-- PostgreSQL database dump complete
--


