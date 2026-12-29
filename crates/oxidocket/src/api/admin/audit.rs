// SPDX-License-Identifier: MPL-2.0

//! Audit log browser (`GET /admin/audit`) and compliance export
//! (`GET /admin/audit/export`, NDJSON or CSV, streamed), sharing one filter.

use std::collections::HashMap;

use axum::{
    Json,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::audit_text;
use crate::{
    api::{
        body::QueryParams,
        pagination::{Page, PageParams},
    },
    audit::{self, IN_SPACES},
    auth::AdminUser,
    crypto::SecretKey,
    error::{ApiError, ApiResult, Problem},
    pi,
    state::AppState,
    users::{self, FieldErrors, UserRef},
};

const MAX_FILTER: usize = 200;
/// Rows fetched per round trip while exporting.
const EXPORT_BATCH: i64 = 500;

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditFilter {
    /// Actor: user id or username.
    pub actor: Option<String>,
    /// Action prefix, e.g. `user.` or `auth.login` (matches `auth.login_failed` too).
    pub action: Option<String>,
    /// Exact target type, e.g. `user`, `project`, `instance`.
    pub target_type: Option<String>,
    /// Exact target id.
    pub target_id: Option<String>,
    pub project_id: Option<Uuid>,
    /// Entries at or after this time (RFC 3339).
    pub from: Option<DateTime<Utc>>,
    /// Entries before this time (RFC 3339).
    pub to: Option<DateTime<Utc>>,
}

/// A validated filter with the actor resolved to an id.
#[derive(Debug, Clone, Serialize)]
struct Resolved {
    actor_id: Option<Uuid>,
    action: Option<String>,
    target_type: Option<String>,
    target_id: Option<String>,
    project_id: Option<Uuid>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    /// Whether entries about personal projects are for the caller.
    #[serde(skip)]
    spaces: bool,
}

fn text_filter(errs: &mut FieldErrors, name: &str, v: Option<String>) -> Option<String> {
    let v = v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())?;
    if v.chars().count() > MAX_FILTER || v.chars().any(char::is_control) {
        errs.add(
            name,
            [format!(
                "must be at most {MAX_FILTER} characters without control characters"
            )],
        );
    }
    Some(v)
}

impl AuditFilter {
    async fn resolve(self, state: &AppState, admin: &AdminUser) -> ApiResult<Resolved> {
        let mut errs = FieldErrors::default();
        let actor = text_filter(&mut errs, "actor", self.actor);
        let action = text_filter(&mut errs, "action", self.action);
        let target_type = text_filter(&mut errs, "target_type", self.target_type);
        let target_id = text_filter(&mut errs, "target_id", self.target_id);
        if let (Some(from), Some(to)) = (self.from, self.to)
            && from >= to
        {
            errs.add("to", ["must be after `from`".to_owned()]);
        }
        errs.into_result()?;
        let actor_id = match actor {
            None => None,
            Some(key) => Some(
                users::id_by_key(&state.db, &state.config.secret_key, &key)
                    .await
                    .map_err(|_| ApiError::invalid("actor", "no such user"))?,
            ),
        };
        Ok(Resolved {
            actor_id,
            action,
            target_type,
            target_id,
            project_id: self.project_id,
            from: self.from,
            to: self.to,
            spaces: admin.knows_spaces(),
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: i64,
    at: DateTime<Utc>,
    actor_id: Option<Uuid>,
    action: String,
    target_type: String,
    target_id: String,
    project_id: Option<Uuid>,
    space_owner_id: Option<Uuid>,
    data: Value,
}

/// One audit log entry.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditEntry {
    pub id: i64,
    pub at: DateTime<Utc>,
    /// `null` for anonymous events (failed logins) or deleted users.
    pub actor: Option<UserRef>,
    pub actor_id: Option<Uuid>,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub project_id: Option<Uuid>,
    #[schema(value_type = Object)]
    pub data: Value,
    /// Human-readable sentence, e.g. "alice deactivated bob".
    pub summary: String,
    /// For an entry about a personal project: whose it was at the time (it
    /// may belong to someone else now). `null` if nobody's, or if that account
    /// is deleted.
    pub space_owner: Option<UserRef>,
    pub space_owner_id: Option<Uuid>,
    /// The target's display name at the time (a board's or token's name, an
    /// issue key, `Name (KEY)` for projects, a username): what the entry
    /// recorded, else its current name. `null` when unknown, e.g. a deleted
    /// target that recorded no name.
    pub target_name: Option<String>,
    /// The target's name now, when it was renamed since (differs from
    /// `target_name`).
    pub target_current_name: Option<String>,
    /// Key of the project the entry belongs to, if it still exists and is not a
    /// personal project.
    pub project_key: Option<String>,
}

/// True of the entries that say nothing about personal projects: not who has one,
/// who opened it, nor that pages went to one or came from one.
const NO_SPACE: &str = "(space_owner_id IS NULL AND target_type <> 'space'
            AND NOT starts_with(action, 'space.')
            AND (data -> 'other_side') IS NULL AND data ->> 'scope' IS DISTINCT FROM 'space'
            AND NOT EXISTS (SELECT 1 FROM projects s
                             WHERE s.id = audit_log.project_id AND s.kind = 'personal'))";

/// Newest first, keyset on `id` (unique and insertion-ordered). Without spaces,
/// also without what an entry about something else counted in them.
async fn fetch(db: &PgPool, f: &Resolved, before: Option<i64>, limit: i64) -> ApiResult<Vec<Row>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, at, actor_id, action, target_type, target_id, project_id, space_owner_id,
                CASE WHEN $11 THEN data ELSE data - '{IN_SPACES}' END AS data
           FROM audit_log
          WHERE ($1::uuid IS NULL OR actor_id = $1)
            AND ($2::text IS NULL OR (action ~>=~ $2 AND ($10::text IS NULL OR action ~<~ $10)
                                      AND starts_with(action, $2)))
            AND ($3::text IS NULL OR target_type = $3)
            AND ($4::text IS NULL OR target_id = $4)
            AND ($5::uuid IS NULL OR project_id = $5)
            AND ($6::timestamptz IS NULL OR at >= $6)
            AND ($7::timestamptz IS NULL OR at < $7)
            AND ($8::bigint IS NULL OR id < $8)
            AND ($11 OR {NO_SPACE})
          ORDER BY id DESC
          LIMIT $9"
    )))
    .bind(f.actor_id)
    .bind(&f.action)
    .bind(&f.target_type)
    .bind(&f.target_id)
    .bind(f.project_id)
    .bind(f.from)
    .bind(f.to)
    .bind(before)
    .bind(limit)
    .bind(f.action.as_deref().and_then(prefix_upper_bound))
    .bind(f.spaces)
    .fetch_all(db)
    .await?)
}

/// The smallest string greater than every string starting with `prefix`,
/// so a prefix filter is a range scan on the `text_pattern_ops` index
/// (byte order, which for UTF-8 is code point order).
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    let last = chars.pop()?;
    let next = (u32::from(last) + 1..=0x0010_FFFF).find_map(char::from_u32)?;
    chars.push(next);
    Some(chars.into_iter().collect())
}

/// The user an entry is about: its target when that is a user, else the
/// `user_id` in its data (e.g. whose session was revoked).
fn subject_id(r: &Row) -> Option<Uuid> {
    if r.target_type == "user" {
        r.target_id.parse().ok()
    } else {
        r.data
            .get("user_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
    }
}

/// Display names for targets, by target type: one query per type present.
/// `(type, SQL)`; each query takes the ids as `$1`, whether personal projects are
/// for the caller as `$2`, and returns `(id, name)`.
const TARGET_NAMES: [(&str, &str); 11] = [
    (
        "project",
        "SELECT id::text, name || ' (' || key || ')' FROM projects WHERE id = ANY($1) AND kind = 'team'",
    ),
    (
        "board",
        "SELECT id::text, name FROM boards WHERE id = ANY($1)",
    ),
    (
        "sprint",
        "SELECT id::text, name FROM sprints WHERE id = ANY($1)",
    ),
    (
        "saved_filter",
        "SELECT id::text, name FROM saved_filters WHERE id = ANY($1)",
    ),
    (
        "api_token",
        "SELECT id::text, name FROM api_tokens WHERE id = ANY($1)",
    ),
    (
        "auth_provider",
        "SELECT id::text, name FROM auth_providers WHERE id = ANY($1)",
    ),
    (
        "issue_type",
        "SELECT id::text, name FROM issue_types WHERE id = ANY($1)",
    ),
    // Status changes target the status (workflow edits target the project).
    (
        "workflow",
        "SELECT id::text, name FROM statuses WHERE id = ANY($1)",
    ),
    (
        "issue",
        "SELECT i.id::text, p.key || '-' || i.number FROM issues i
           JOIN projects p ON p.id = i.project_id WHERE i.id = ANY($1)",
    ),
    (
        "comment",
        "SELECT c.id::text, p.key || '-' || i.number FROM comments c
           JOIN issues i ON i.id = c.issue_id JOIN projects p ON p.id = i.project_id
          WHERE c.id = ANY($1)",
    ),
    // Not its title: administrators read this log, also about pages that they
    // cannot open. The page may have moved to a space since.
    (
        "page",
        "SELECT g.id::text, g.short_id FROM pages g JOIN projects p ON p.id = g.project_id
          WHERE g.id = ANY($1) AND ($2 OR p.kind = 'team')",
    ),
];

/// The table whose `name` column is free text, for a target type.
fn pi_table(target_type: &str) -> Option<&'static str> {
    match target_type {
        "saved_filter" => Some("saved_filters"),
        "api_token" => Some("api_tokens"),
        _ => None,
    }
}

/// Current names of the entries' targets (users excluded: they resolve as
/// subjects), keyed by `(target_type, target_id)`.
async fn target_names(
    db: &PgPool,
    key: &SecretKey,
    rows: &[Row],
    spaces: bool,
) -> ApiResult<HashMap<(String, String), String>> {
    let mut out = HashMap::new();
    for (kind, sql) in TARGET_NAMES {
        let mut ids: Vec<Uuid> = rows
            .iter()
            .filter(|r| r.target_type == kind)
            .filter_map(|r| r.target_id.parse().ok())
            .collect();
        if ids.is_empty() {
            continue;
        }
        ids.sort_unstable();
        ids.dedup();
        let mut found: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(&ids)
            .bind(spaces)
            .fetch_all(db)
            .await?;
        // Names that people type are stored tokenised (`crate::pi`).
        if let Some(table) = pi_table(kind) {
            let mut batch = pi::Batch::new();
            for (id, name) in &mut found {
                batch.text(pi::Owner::new(table, &*id, "name"), name);
            }
            batch.resolve(&mut *db.acquire().await?, key).await?;
        }
        out.extend(
            found
                .into_iter()
                .map(|(id, name)| ((kind.to_owned(), id), name)),
        );
    }
    Ok(out)
}

/// The target's name as the entry recorded it, in the same form as the
/// current-name lookups (`Name (KEY)` for projects).
fn recorded_name(target_type: &str, data: &Value) -> Option<String> {
    let field = |k: &str| data.get(k).and_then(Value::as_str);
    if target_type == "project" {
        return Some(format!("{} ({})", field("name")?, field("key")?));
    }
    ["name", "key", "short_id"]
        .into_iter()
        .find_map(field)
        .map(str::to_owned)
}

/// How much of an entry to resolve: everything for the browser, only
/// actors for the export (it emits neither names nor summaries).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolve {
    Full,
    ActorsOnly,
}

/// Resolve actors, subjects, targets and projects in a few queries and
/// build API entries.
async fn entries(
    db: &PgPool,
    key: &SecretKey,
    mut rows: Vec<Row>,
    resolve: Resolve,
    spaces: bool,
) -> ApiResult<Vec<AuditEntry>> {
    let full = resolve == Resolve::Full;
    let mut ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|r| {
            let named = [subject_id(r), r.space_owner_id].map(|id| id.filter(|_| full));
            [r.actor_id, named[0], named[1]]
        })
        .flatten()
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let refs = users::refs_by_ids(db, key, &ids).await?;
    // Values sealed inside the payloads (an address, a user agent, a rename)
    // are shown to the administrators who may read the log.
    for r in &mut rows {
        audit::open_fields(key, &mut r.data);
    }
    let names = if full {
        target_names(db, key, &rows, spaces).await?
    } else {
        HashMap::new()
    };
    let mut project_ids: Vec<Uuid> = rows
        .iter()
        .filter(|_| full)
        .filter_map(|r| r.project_id)
        .collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    // `None`: a personal space, which has no key to show.
    let keys: HashMap<Uuid, Option<String>> = if project_ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, (Uuid, Option<String>)>(
            "SELECT id, CASE kind WHEN 'team' THEN key END FROM projects WHERE id = ANY($1)",
        )
        .bind(&project_ids)
        .fetch_all(db)
        .await?
        .into_iter()
        .collect()
    };
    Ok(rows
        .into_iter()
        .map(|r| {
            let actor = r.actor_id.and_then(|id| refs.get(&id).cloned());
            let subject_id = subject_id(&r);
            let subject = subject_id.and_then(|id| refs.get(&id));
            let current = if r.target_type == "user" {
                subject.map(|u| u.username.clone())
            } else {
                names
                    .get(&(r.target_type.clone(), r.target_id.clone()))
                    .cloned()
            };
            // History keeps the name at the time; a rename since is extra.
            let recorded =
                recorded_name(&r.target_type, &r.data).filter(|_| r.target_type != "user");
            let target_current_name = current
                .clone()
                .filter(|c| recorded.as_ref().is_some_and(|n| n != c));
            let target_name = recorded.or(current);
            let project = r.project_id.and_then(|id| keys.get(&id).cloned());
            let space_owner = r.space_owner_id.and_then(|id| refs.get(&id).cloned());
            let project_name = match &project {
                Some(None) => Some(audit_text::whose_space(
                    r.space_owner_id,
                    space_owner.as_ref(),
                    r.actor_id,
                )),
                other => other.clone().flatten(),
            };
            let summary = audit_text::summarize(&audit_text::Context {
                actor: actor.as_ref().map(|a| a.username.as_str()),
                subject: subject.map(|u| u.username.as_str()),
                about_self: subject_id.is_some() && subject_id == r.actor_id,
                action: &r.action,
                target_type: &r.target_type,
                target: target_name.as_deref(),
                project: project_name.as_deref(),
                data: &r.data,
            });
            AuditEntry {
                id: r.id,
                at: r.at,
                actor,
                actor_id: r.actor_id,
                action: r.action,
                target_type: r.target_type,
                target_id: r.target_id,
                project_id: r.project_id,
                data: r.data,
                summary,
                space_owner,
                space_owner_id: r.space_owner_id,
                target_name,
                target_current_name,
                project_key: project.flatten(),
            }
        })
        .collect())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuditPage {
    pub items: Vec<AuditEntry>,
    pub next_cursor: Option<String>,
    /// False for a token that does not include personal projects: entries about
    /// them are left out of what it reads, if there are any.
    pub personal_spaces_included: bool,
}

/// Browse the audit log, newest first. All filters combine. For a token that does
/// not include personal projects, entries about them are left out.
#[utoipa::path(
    get, path = "/admin/audit", tag = "admin", operation_id = "listAuditLog",
    params(AuditFilter, PageParams),
    responses(
        (status = 200, body = AuditPage),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_audit(
    State(state): State<AppState>,
    admin: AdminUser,
    QueryParams(filter): QueryParams<AuditFilter>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<AuditPage>> {
    let filter = filter.resolve(&state, &admin).await?;
    let rows = fetch(
        &state.db,
        &filter,
        page.after()?,
        i64::from(page.limit()) + 1,
    )
    .await?;
    let page_rows = Page::from_rows(rows, page.limit(), |r| r.id);
    Ok(Json(AuditPage {
        items: entries(
            &state.db,
            &state.config.secret_key,
            page_rows.items,
            Resolve::Full,
            filter.spaces,
        )
        .await?,
        next_cursor: page_rows.next_cursor,
        personal_spaces_included: filter.spaces,
    }))
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    #[default]
    Ndjson,
    Csv,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ExportParams {
    /// `ndjson` (default) or `csv`.
    #[param(inline)]
    pub format: Option<ExportFormat>,
}

const CSV_COLUMNS: &str =
    "id,at,actor_id,actor_username,action,target_type,target_id,project_id,data,space_owner_id";

/// What an export starts with. One without personal projects says so in the file
/// itself, also if it has no entries: as its first line, and in CSV as a column
/// ([`render`] fills it), since every line there is an entry.
fn export_head(format: ExportFormat, spaces: bool) -> String {
    match (format, spaces) {
        (ExportFormat::Ndjson, true) => String::new(),
        (ExportFormat::Ndjson, false) => "{\"personal_spaces_included\":false}\n".to_owned(),
        (ExportFormat::Csv, true) => format!("{CSV_COLUMNS}\r\n"),
        (ExportFormat::Csv, false) => format!("{CSV_COLUMNS},personal_spaces_included\r\n"),
    }
}

/// Leading characters that make spreadsheets evaluate a cell as a formula,
/// including the full-width forms some of them normalise.
const FORMULA_STARTS: [char; 11] = [
    '=', '+', '-', '@', '\t', '\r', '\n', '\u{FF1D}', '\u{FF0B}', '\u{FF0D}', '\u{FF20}',
];

/// One CSV cell: always quoted, quotes doubled, and a leading formula
/// character neutralised with `'`.
fn csv_cell(s: &str) -> String {
    let guarded = if s.starts_with(FORMULA_STARTS) {
        format!("'{s}")
    } else {
        s.to_owned()
    };
    format!("\"{}\"", guarded.replace('"', "\"\""))
}

fn render(format: ExportFormat, entries: &[AuditEntry], spaces: bool) -> String {
    let mut out = String::new();
    for e in entries {
        match format {
            ExportFormat::Ndjson => {
                // Everything but the derived summary: the export is the record.
                let line = json!({
                    "id": e.id, "at": e.at, "actor_id": e.actor_id,
                    "actor_username": e.actor.as_ref().map(|a| &a.username),
                    "action": e.action, "target_type": e.target_type, "target_id": e.target_id,
                    "project_id": e.project_id, "data": e.data,
                    "space_owner_id": e.space_owner_id,
                });
                out.push_str(&line.to_string());
                out.push('\n');
            }
            ExportFormat::Csv => {
                let opt = |v: Option<Uuid>| v.map(|u| u.to_string()).unwrap_or_default();
                let cells = [
                    e.id.to_string(),
                    e.at.to_rfc3339(),
                    opt(e.actor_id),
                    e.actor
                        .as_ref()
                        .map(|a| a.username.clone())
                        .unwrap_or_default(),
                    e.action.clone(),
                    e.target_type.clone(),
                    e.target_id.clone(),
                    opt(e.project_id),
                    e.data.to_string(),
                    opt(e.space_owner_id),
                ];
                let mut row: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
                if !spaces {
                    row.push(csv_cell("false"));
                }
                out.push_str(&row.join(","));
                out.push_str("\r\n");
            }
        }
    }
    out
}

/// Export the audit log for compliance, newest first, honouring the same
/// filters as `GET /admin/audit`. Streams NDJSON (one entry per line) or
/// CSV. The export itself is audited. For a token that does not include personal
/// projects, entries about them are left out, and the export says so whether there
/// are any or not: NDJSON starts with the line
/// `{"personal_spaces_included":false}`, CSV has a column of that name, and the
/// name of the file ends in `-without-personal-spaces`.
#[utoipa::path(
    get, path = "/admin/audit/export", tag = "admin", operation_id = "exportAuditLog",
    params(AuditFilter, ExportParams),
    responses(
        (status = 200, description = "NDJSON (`application/x-ndjson`) or CSV (`text/csv`) stream",
         content_type = "application/x-ndjson", body = String),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn export_audit(
    State(state): State<AppState>,
    admin: AdminUser,
    QueryParams(filter): QueryParams<AuditFilter>,
    QueryParams(params): QueryParams<ExportParams>,
) -> ApiResult<Response> {
    let format = params.format.unwrap_or_default();
    let filter = filter.resolve(&state, &admin).await?;
    let person = admin.user().map_or(Uuid::nil(), |u| u.id);
    let room = state.answers.stream(person).await?;
    let mut data = json!({ "format": format!("{format:?}").to_lowercase(),
        "personal_spaces_included": filter.spaces });
    // Who may know of spaces can have asked for one, so what they asked for is
    // for those who may know as well, whatever it was.
    if filter.spaces {
        data[IN_SPACES] = json!({ "filter": filter });
    } else {
        data["filter"] = json!(filter);
    }
    audit::record(
        &state.db,
        admin
            .actor()
            .entry("audit.export", "audit_log", &"export", data),
    )
    .await?;

    let db = state.db.clone();
    let secret = state.config.secret_key.clone();
    let spaces = filter.spaces;
    let head = export_head(format, spaces);
    let head = (!head.is_empty()).then(|| Ok(Bytes::from(head)));
    // State: (cursor, finished). Each step fetches one batch, so no
    // connection or transaction is held for the whole download.
    let batches = futures_util::stream::try_unfold((None::<i64>, false), move |(before, done)| {
        let (db, filter, secret) = (db.clone(), filter.clone(), secret.clone());
        async move {
            if done {
                return Ok::<_, ApiError>(None);
            }
            let rows = fetch(&db, &filter, before, EXPORT_BATCH).await?;
            let finished = rows.len() < usize::try_from(EXPORT_BATCH).unwrap_or(0);
            let Some(last) = rows.last().map(|r| r.id) else {
                return Ok(None);
            };
            let chunk = render(
                format,
                &entries(&db, &secret, rows, Resolve::ActorsOnly, spaces).await?,
                spaces,
            );
            Ok(Some((Bytes::from(chunk), (Some(last), finished))))
        }
    });
    let body = Body::from_stream(futures_util::stream::iter(head).chain(batches));
    let (content_type, ext) = match format {
        ExportFormat::Ndjson => ("application/x-ndjson", "ndjson"),
        ExportFormat::Csv => ("text/csv; charset=utf-8", "csv"),
    };
    let filename = format!(
        "attachment; filename=\"oxidocket-audit-{}{}.{ext}\"",
        Utc::now().format("%Y%m%dT%H%M%SZ"),
        if spaces {
            ""
        } else {
            "-without-personal-spaces"
        }
    );
    let mut res = body.into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(v) = HeaderValue::from_str(&filename) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(room.keep(res))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_audit))
        .routes(routes!(audit_facets))
        .routes(routes!(export_audit))
}

#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct Facet {
    pub value: String,
    pub count: i64,
}

/// Values to offer in the audit filters, most frequent first.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditFacets {
    pub actions: Vec<Facet>,
    pub target_types: Vec<Facet>,
    /// False for a token that does not include personal projects: entries about
    /// them are not counted.
    pub personal_spaces_included: bool,
}

/// Distinct actions and target types in the audit log, with counts, for the
/// console's filter dropdowns.
#[utoipa::path(
    get, path = "/admin/audit/facets", tag = "admin", operation_id = "getAuditFacets",
    responses(
        (status = 200, body = AuditFacets),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn audit_facets(
    State(state): State<AppState>,
    admin: AdminUser,
) -> ApiResult<Json<AuditFacets>> {
    let spaces = admin.knows_spaces();
    // Both columns are indexed, so without the condition these are index-only
    // scans.
    let entries = if spaces { "true" } else { NO_SPACE };
    let count = async |column: &str| {
        sqlx::query_as::<_, Facet>(sqlx::AssertSqlSafe(format!(
            "SELECT {column} AS value, count(*) AS count FROM audit_log
              WHERE {entries} GROUP BY {column} ORDER BY count(*) DESC, {column}"
        )))
        .fetch_all(&state.db)
        .await
    };
    Ok(Json(AuditFacets {
        actions: count("action").await?,
        target_types: count("target_type").await?,
        personal_spaces_included: spaces,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_are_quoted_and_formula_safe() {
        assert_eq!(csv_cell("plain"), "\"plain\"");
        assert_eq!(csv_cell("a\"b,c"), "\"a\"\"b,c\"");
        for formula in [
            "=HYPERLINK(1)",
            "-1+1",
            "+1",
            "@SUM(A1)",
            "\tx",
            "\rx",
            "\nx",
            "＝1+1",
            "＋1",
            "－1",
            "＠x",
        ] {
            assert_eq!(csv_cell(formula), format!("\"'{formula}\""), "{formula:?}");
        }
    }

    #[test]
    fn prefix_bounds() {
        assert_eq!(prefix_upper_bound("auth."), Some("auth/".into()));
        assert_eq!(prefix_upper_bound("user"), Some("uses".into()));
        assert_eq!(prefix_upper_bound("\u{D7FF}"), Some("\u{E000}".into()));
        assert_eq!(prefix_upper_bound("\u{10FFFF}"), None);
        assert_eq!(prefix_upper_bound(""), None);
    }
}
