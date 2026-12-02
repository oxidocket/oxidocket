//! Where personal information may live in the database: every `text`,
//! `varchar`, `jsonb`, `inet`, `bytea` and text-array column of every table,
//! classified in this one list. A test (`tests/pii_encryption.rs`) compares it
//! with the live schema, so a new column that is not classified here fails the
//! build: whoever adds it must decide what it holds.
//!
//! The product rule is that personal data is encrypted by the application
//! before it reaches the database (see `docs/operations.md`).

/// What a column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Nothing that identifies a person (ids, enums, keys, structure, hashes
    /// of random secrets, organisation data such as project names).
    NotPii,
    /// Personal data, sealed by the application (`crypto::SecretKey::seal`,
    /// bound to its row); or a column of a previous release that now holds a
    /// placeholder or NULL until the contract step drops it.
    Sealed,
    /// A keyed blind index (`SecretKey::mac`) of a sealed value.
    BlindIndex,
    /// Only a keyed or unkeyed one-way hash is stored.
    Hashed,
    /// A column of the previous release that holds a placeholder or NULL until
    /// the contract release drops it: whatever an older pod writes there is
    /// sealed (or purged) by the housekeeping within a minute.
    LegacyPlaintext,
    /// A document whose structure is not personal but whose members can be:
    /// each such member is sealed inside it (`sealed_json`) or kept as an id.
    Mixed,
    /// Free text people write (issue descriptions, comments, summaries, filter
    /// queries). It can mention people; tokenising those mentions into an
    /// encrypted table is the "PI tokenisation" item of `TODO.md`.
    FreeTextPending,
}

/// `(table, column, class)`.
pub const COLUMNS: &[(&str, &str, Class)] = &[
    ("api_tokens", "name", Class::FreeTextPending),
    ("api_tokens", "token_hash", Class::Hashed),
    ("api_tokens", "token_prefix", Class::NotPii),
    ("api_tokens", "scopes", Class::NotPii),
    ("api_tokens", "mcp_grants", Class::NotPii),
    ("audit_log", "action", Class::NotPii),
    ("audit_log", "target_type", Class::NotPii),
    ("audit_log", "target_id", Class::NotPii),
    ("audit_log", "data", Class::Mixed),
    ("auth_providers", "kind", Class::NotPii),
    ("auth_providers", "name", Class::NotPii),
    ("auth_providers", "config", Class::NotPii),
    ("auth_providers", "secrets", Class::Sealed),
    ("auth_providers", "secret_names", Class::NotPii),
    ("board_columns", "name", Class::NotPii),
    ("board_columns", "wip_enforce", Class::NotPii),
    ("board_ranks", "rank", Class::NotPii),
    ("boards", "name", Class::NotPii),
    ("boards", "kind", Class::NotPii),
    ("boards", "filter", Class::NotPii),
    ("boards", "filter_oql", Class::FreeTextPending),
    ("boards", "swimlanes", Class::NotPii),
    ("boards", "ordering", Class::NotPii),
    ("boards", "sprint_manager_role", Class::NotPii),
    ("comments", "body", Class::FreeTextPending),
    ("instance_key_check", "value", Class::Hashed),
    ("instance_settings", "settings", Class::NotPii),
    ("issue_history", "field", Class::NotPii),
    ("issue_history", "old_value", Class::FreeTextPending),
    ("issue_history", "new_value", Class::FreeTextPending),
    ("issue_links", "kind", Class::NotPii),
    ("issue_types", "name", Class::NotPii),
    ("issue_types", "description", Class::NotPii),
    ("issue_types", "icon", Class::NotPii),
    ("issue_types", "color", Class::NotPii),
    ("issues", "summary", Class::FreeTextPending),
    ("issues", "description", Class::FreeTextPending),
    ("issues", "priority", Class::NotPii),
    ("issues", "labels", Class::FreeTextPending),
    ("issues", "rank", Class::NotPii),
    ("jobs", "kind", Class::NotPii),
    ("jobs", "payload", Class::Mixed),
    ("jobs", "status", Class::NotPii),
    ("jobs", "locked_by", Class::NotPii),
    ("jobs", "last_error", Class::FreeTextPending),
    ("jobs", "result", Class::Mixed),
    ("login_attempts", "kind", Class::NotPii),
    ("login_attempts", "ip", Class::Hashed),
    ("login_attempts", "key", Class::Hashed),
    ("notifications", "reasons", Class::NotPii),
    ("notifications", "fields", Class::NotPii),
    ("oidc_used_states", "state_hash", Class::Hashed),
    ("portability_archives", "kind", Class::NotPii),
    ("portability_archives", "scope", Class::NotPii),
    ("portability_archives", "source", Class::NotPii),
    ("portability_archives", "project_ids", Class::NotPii),
    ("portability_archives", "filename", Class::FreeTextPending),
    ("portability_archives", "sha256", Class::NotPii),
    ("portability_archives", "analysis", Class::Mixed),
    ("portability_archives", "failure", Class::FreeTextPending),
    ("portability_archives", "result", Class::Mixed),
    ("portability_chunks", "data", Class::Sealed),
    ("project_members", "role", Class::NotPii),
    ("projects", "key", Class::NotPii),
    ("projects", "name", Class::NotPii),
    ("projects", "description", Class::FreeTextPending),
    ("projects", "visibility", Class::NotPii),
    ("projects", "color", Class::NotPii),
    ("projects", "icon", Class::NotPii),
    ("saml_assertion_ids", "assertion_id", Class::NotPii),
    ("saved_filters", "name", Class::FreeTextPending),
    ("saved_filters", "description", Class::FreeTextPending),
    ("saved_filters", "oql", Class::FreeTextPending),
    ("saved_filters", "visibility", Class::NotPii),
    ("sessions", "token_hash", Class::Hashed),
    ("sessions", "user_agent", Class::LegacyPlaintext),
    ("sessions", "ip", Class::LegacyPlaintext),
    ("sessions", "ip_ct", Class::Sealed),
    ("sessions", "user_agent_ct", Class::Sealed),
    ("sessions", "proves_password", Class::Hashed),
    ("sprints", "name", Class::NotPii),
    ("sprints", "goal", Class::FreeTextPending),
    ("sprints", "state", Class::NotPii),
    ("sprints", "snapshot", Class::NotPii),
    ("sso_flows", "state_hash", Class::Hashed),
    ("sso_flows", "browser_hash", Class::Hashed),
    ("statuses", "name", Class::NotPii),
    ("statuses", "category", Class::NotPii),
    ("statuses", "color", Class::NotPii),
    ("users", "username", Class::LegacyPlaintext),
    ("users", "email", Class::LegacyPlaintext),
    ("users", "display_name", Class::LegacyPlaintext),
    ("users", "password_hash", Class::Hashed),
    ("users", "auth_source", Class::NotPii),
    ("users", "external_id", Class::LegacyPlaintext),
    ("users", "avatar_url", Class::LegacyPlaintext),
    ("users", "preferences", Class::NotPii),
    ("users", "email_ct", Class::Sealed),
    ("users", "email_bidx", Class::BlindIndex),
    ("users", "external_id_ct", Class::Sealed),
    ("users", "external_id_bidx", Class::BlindIndex),
    ("users", "username_ct", Class::Sealed),
    ("users", "username_bidx", Class::BlindIndex),
    ("users", "display_name_ct", Class::Sealed),
    ("users", "avatar_url_ct", Class::Sealed),
];

/// The class of a column, if it is listed.
pub fn class_of(table: &str, column: &str) -> Option<Class> {
    COLUMNS
        .iter()
        .find(|(t, c, _)| *t == table && *c == column)
        .map(|(_, _, class)| *class)
}
