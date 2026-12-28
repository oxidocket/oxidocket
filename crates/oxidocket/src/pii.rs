// SPDX-License-Identifier: MPL-2.0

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
    /// bound to its row).
    Sealed,
    /// A keyed blind index (`SecretKey::mac`) of a sealed value.
    BlindIndex,
    /// Only a keyed or unkeyed one-way hash is stored.
    Hashed,
    /// A document whose structure is not personal but whose members can be:
    /// each such member is sealed inside it (`sealed_json`) or kept as an id.
    Mixed,
    /// Free text people write (issue descriptions, comments, summaries,
    /// filter queries). It can contain personal information (email
    /// addresses): every write goes through `crate::pi::tokenise`, which
    /// stores a reference into the sealed `pi_values` table in place of each
    /// address, and every read interpolates them back.
    Tokenised,
    /// System diagnostics (job errors, import failures) that may quote
    /// personal information: written through `crate::pi::redact`, which
    /// replaces each address with a placeholder. Nothing is recoverable.
    Redacted,
    /// A short identifier (a label, a file name the server chose) that cannot
    /// hold personal information: a value that looks like an address is
    /// refused at write.
    Rejected,
}

/// `(table, column, class)`.
pub const COLUMNS: &[(&str, &str, Class)] = &[
    ("api_tokens", "name", Class::Tokenised),
    ("api_tokens", "token_hash", Class::Hashed),
    ("api_tokens", "token_prefix", Class::NotPii),
    ("api_tokens", "scopes", Class::NotPii),
    ("api_tokens", "mcp_grants", Class::NotPii),
    ("attachments", "name_ct", Class::Sealed),
    ("attachments", "media_type", Class::NotPii),
    ("attachments", "sha256", Class::Hashed),
    ("attachments", "state", Class::NotPii),
    ("attachment_chunks", "data", Class::Sealed),
    ("attachment_previews", "state", Class::NotPii),
    ("attachment_previews", "reason", Class::NotPii),
    ("attachment_previews", "sha256", Class::Hashed),
    ("attachment_preview_chunks", "data", Class::Sealed),
    ("attachment_refs", "owner_table", Class::NotPii),
    ("attachment_mentions", "owner_table", Class::NotPii),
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
    ("boards", "filter_oql", Class::Tokenised),
    ("boards", "swimlanes", Class::NotPii),
    ("boards", "ordering", Class::NotPii),
    ("boards", "sprint_manager_role", Class::NotPii),
    ("comments", "body", Class::Tokenised),
    ("email_settings", "provider", Class::NotPii),
    // The sender's addresses are sealed even when they look like
    // `noreply@example.com`: nothing stops an administrator from entering a
    // person's address or name, and a shared mailbox is personal data too.
    ("email_settings", "from_address_ct", Class::Sealed),
    ("email_settings", "from_name_ct", Class::Sealed),
    ("email_settings", "reply_to_ct", Class::Sealed),
    // Region, AWS access key id (an account identifier), configuration set.
    ("email_settings", "config", Class::NotPii),
    ("email_settings", "secrets", Class::Sealed),
    ("email_settings", "secret_names", Class::NotPii),
    ("instance_key_check", "value", Class::Hashed),
    ("instance_settings", "settings", Class::NotPii),
    ("invitations", "email_ct", Class::Sealed),
    ("invitations", "email_bidx", Class::BlindIndex),
    ("invitations", "token_hash", Class::Hashed),
    ("issue_history", "field", Class::NotPii),
    ("issue_history", "old_value", Class::Tokenised),
    ("issue_history", "new_value", Class::Tokenised),
    ("issue_links", "kind", Class::NotPii),
    ("issue_types", "name", Class::NotPii),
    ("issue_types", "description", Class::NotPii),
    ("issue_types", "icon", Class::NotPii),
    ("issue_types", "color", Class::NotPii),
    ("issues", "summary", Class::Tokenised),
    ("issues", "description", Class::Tokenised),
    ("issues", "priority", Class::NotPii),
    ("issues", "labels", Class::Rejected),
    ("issues", "rank", Class::NotPii),
    ("jobs", "kind", Class::NotPii),
    ("jobs", "payload", Class::Mixed),
    ("jobs", "status", Class::NotPii),
    ("jobs", "locked_by", Class::NotPii),
    ("jobs", "last_error", Class::Redacted),
    ("jobs", "result", Class::Mixed),
    ("login_attempts", "kind", Class::NotPii),
    ("login_attempts", "ip", Class::Hashed),
    ("login_attempts", "key", Class::Hashed),
    ("notifications", "reasons", Class::NotPii),
    ("notifications", "fields", Class::NotPii),
    ("notification_areas", "area", Class::NotPii),
    ("notifications", "area", Class::NotPii),
    ("oidc_used_states", "state_hash", Class::Hashed),
    ("portability_archives", "kind", Class::NotPii),
    ("portability_archives", "scope", Class::NotPii),
    ("portability_archives", "source", Class::NotPii),
    ("portability_archives", "project_ids", Class::NotPii),
    ("portability_archives", "filename", Class::Rejected),
    ("portability_archives", "sha256", Class::NotPii),
    ("portability_archives", "analysis", Class::Mixed),
    ("portability_archives", "failure", Class::Mixed),
    ("portability_archives", "result", Class::Mixed),
    // Keyed: the warnings can name people.
    ("portability_archives", "seen_risks", Class::Hashed),
    ("pi_values", "kind", Class::NotPii),
    ("pi_values", "owner_table", Class::NotPii),
    ("pi_values", "owner_id", Class::NotPii),
    ("pi_values", "owner_column", Class::NotPii),
    ("pi_values", "value_ct", Class::Sealed),
    ("pi_values", "value_bidx", Class::BlindIndex),
    ("pi_value_aliases", "alias_bidx", Class::BlindIndex),
    ("portability_chunks", "data", Class::Sealed),
    ("page_versions", "title", Class::Tokenised),
    ("page_versions", "body", Class::Tokenised),
    // The words of the tokenised title and body: a reference leaves nothing.
    ("page_words", "words", Class::Redacted),
    ("page_words", "more", Class::Redacted),
    ("pages", "short_id", Class::NotPii),
    ("pages", "title", Class::Tokenised),
    // Made of a title or typed, after `pi::redact` took the addresses out.
    ("pages", "slug", Class::Redacted),
    ("pages", "body", Class::Tokenised),
    ("pages", "rank", Class::NotPii),
    ("project_members", "role", Class::NotPii),
    ("projects", "kind", Class::NotPii),
    ("projects", "key", Class::NotPii),
    ("projects", "name", Class::NotPii),
    ("projects", "description", Class::Tokenised),
    ("projects", "visibility", Class::NotPii),
    ("projects", "color", Class::NotPii),
    ("projects", "icon", Class::NotPii),
    ("saml_assertion_ids", "assertion_id", Class::NotPii),
    ("saved_filters", "name", Class::Tokenised),
    ("saved_filters", "description", Class::Tokenised),
    ("saved_filters", "oql", Class::Tokenised),
    ("saved_filters", "visibility", Class::NotPii),
    ("saved_filters", "name_bidx", Class::BlindIndex),
    ("saved_filters", "name_sort", Class::Redacted),
    ("sessions", "token_hash", Class::Hashed),
    ("sessions", "ip_ct", Class::Sealed),
    ("sessions", "user_agent_ct", Class::Sealed),
    ("sessions", "proves_password", Class::Hashed),
    ("space_access", "reason", Class::Tokenised),
    ("space_names", "name_bidx", Class::BlindIndex),
    ("space_names", "name_ct", Class::Sealed),
    ("sprints", "name", Class::NotPii),
    ("sprints", "goal", Class::Tokenised),
    ("sprints", "state", Class::NotPii),
    ("sprints", "snapshot", Class::NotPii),
    ("sso_flows", "state_hash", Class::Hashed),
    ("sso_flows", "browser_hash", Class::Hashed),
    ("statuses", "name", Class::NotPii),
    ("statuses", "category", Class::NotPii),
    ("statuses", "color", Class::NotPii),
    // What a text links to: a page's short id (with the host, if the text has
    // that), a ticket's key.
    ("text_links", "to_page", Class::NotPii),
    ("text_links", "to_key", Class::NotPii),
    ("users", "password_hash", Class::Hashed),
    ("users", "auth_source", Class::NotPii),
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
