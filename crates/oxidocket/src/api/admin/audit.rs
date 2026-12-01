//! Audit log browser (`GET /admin/audit`) and compliance export
//! (`GET /admin/audit/export`, NDJSON or CSV, streamed), sharing one filter.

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

use super::admin_entry;
use crate::{
    api::{
        body::QueryParams,
        pagination::{Page, PageParams},
    },
    audit,
    auth::AdminUser,
    error::{ApiError, ApiResult, Problem},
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
    async fn resolve(self, db: &PgPool) -> ApiResult<Resolved> {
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
                users::get_by_key(db, &key)
                    .await
                    .map_err(|_| ApiError::invalid("actor", "no such user"))?
                    .id,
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
    /// Human-readable one-liner, e.g. "alice changed instance settings (banner)".
    pub summary: String,
}

/// Newest first, keyset on `id` (unique and insertion-ordered).
async fn fetch(db: &PgPool, f: &Resolved, before: Option<i64>, limit: i64) -> ApiResult<Vec<Row>> {
    Ok(sqlx::query_as(
        "SELECT id, at, actor_id, action, target_type, target_id, project_id, data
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
          ORDER BY id DESC
          LIMIT $9",
    )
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

/// Resolve actors and subjects in one query and build API entries.
async fn entries(db: &PgPool, rows: Vec<Row>) -> ApiResult<Vec<AuditEntry>> {
    let mut ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|r| [r.actor_id, subject_id(r)])
        .flatten()
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let refs = users::refs_by_ids(db, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let actor = r.actor_id.and_then(|id| refs.get(&id).cloned());
            let subject_id = subject_id(&r);
            let subject = subject_id.and_then(|id| refs.get(&id));
            let summary = summarize(&Summary {
                actor: actor.as_ref(),
                subject: subject.map(|u| u.username.as_str()),
                about_self: subject_id.is_some() && subject_id == r.actor_id,
                action: &r.action,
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
            }
        })
        .collect())
}

/// Verb phrases for known actions. `{user}` is the entry's subject and
/// `{kind}` a job kind. Unknown actions fall back to their name.
fn describe(action: &str, about_self: bool) -> Option<&'static str> {
    Some(match action {
        "auth.login" => "signed in",
        "auth.login_failed" => "failed to sign in as {user}",
        "auth.logout" => "signed out",
        "auth.session_revoke" => "revoked one of their sessions",
        "user.signup" => "signed up",
        "user.create" => "created {user}",
        "user.update" if about_self => "updated their profile",
        "user.update" => "updated {user}",
        "user.password_reset" => "reset {user}'s password",
        "user.password_change" => "changed their password",
        "user.password_change_failed" => "entered a wrong current password",
        "user.unlock" => "unlocked {user}",
        "user.sessions_revoke" if about_self => "signed out everywhere",
        "user.sessions_revoke" => "signed {user} out everywhere",
        "session.revoke" => "revoked a session of {user}",
        "token.create" => "created an API token",
        "token.revoke" => "revoked an API token",
        "token.revoke_all" => "revoked all their API tokens",
        "instance.settings_update" => "changed instance settings",
        "audit.export" => "exported the audit log",
        "job.retry" => "retried a job ({kind})",
        "job.cancel" => "cancelled a job ({kind})",
        _ => return None,
    })
}

struct Summary<'a> {
    actor: Option<&'a UserRef>,
    /// Username of the user the entry is about, if resolvable.
    subject: Option<&'a str>,
    about_self: bool,
    action: &'a str,
    data: &'a Value,
}

fn summarize(s: &Summary<'_>) -> String {
    let (actor, action, data) = (s.actor, s.action, s.data);
    let who = actor.map_or("Someone", |a| a.username.as_str());
    let what = describe(action, s.about_self).map_or_else(
        || format!("performed {action}"),
        |t| {
            t.replace("{user}", s.subject.unwrap_or("an unknown account"))
                .replace(
                    "{kind}",
                    data.get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown kind"),
                )
        },
    );
    let detail = data
        .get("changes")
        .and_then(Value::as_object)
        .filter(|c| !c.is_empty())
        .map(|c| {
            format!(
                " ({})",
                c.keys().map(String::as_str).collect::<Vec<_>>().join(", ")
            )
        })
        .unwrap_or_default();
    format!("{who} {what}{detail}")
}

/// Browse the audit log, newest first. All filters combine.
#[utoipa::path(
    get, path = "/admin/audit", tag = "admin", operation_id = "listAuditLog",
    params(AuditFilter, PageParams),
    responses(
        (status = 200, body = Page<AuditEntry>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_audit(
    State(state): State<AppState>,
    _admin: AdminUser,
    QueryParams(filter): QueryParams<AuditFilter>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<Page<AuditEntry>>> {
    let filter = filter.resolve(&state.db).await?;
    let rows = fetch(
        &state.db,
        &filter,
        page.after()?,
        i64::from(page.limit()) + 1,
    )
    .await?;
    let page_rows = Page::from_rows(rows, page.limit(), |r| r.id);
    Ok(Json(Page {
        items: entries(&state.db, page_rows.items).await?,
        next_cursor: page_rows.next_cursor,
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
    pub format: Option<ExportFormat>,
}

const CSV_HEADER: &str =
    "id,at,actor_id,actor_username,action,target_type,target_id,project_id,data\r\n";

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

fn render(format: ExportFormat, entries: &[AuditEntry]) -> String {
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
                ];
                let row: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
                out.push_str(&row.join(","));
                out.push_str("\r\n");
            }
        }
    }
    out
}

/// Export the audit log for compliance, newest first, honouring the same
/// filters as `GET /admin/audit`. Streams NDJSON (one entry per line) or
/// CSV. The export itself is audited.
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
    let filter = filter.resolve(&state.db).await?;
    audit::record(
        &state.db,
        admin_entry(
            &admin,
            "audit.export",
            "audit_log",
            &"export",
            json!({ "format": format!("{format:?}").to_lowercase(), "filter": filter }),
        ),
    )
    .await?;

    let db = state.db.clone();
    let header = matches!(format, ExportFormat::Csv).then(|| Ok(Bytes::from(CSV_HEADER)));
    // State: (cursor, finished). Each step fetches one batch, so no
    // connection or transaction is held for the whole download.
    let batches = futures_util::stream::try_unfold((None::<i64>, false), move |(before, done)| {
        let (db, filter) = (db.clone(), filter.clone());
        async move {
            if done {
                return Ok::<_, ApiError>(None);
            }
            let rows = fetch(&db, &filter, before, EXPORT_BATCH).await?;
            let finished = rows.len() < usize::try_from(EXPORT_BATCH).unwrap_or(0);
            let Some(last) = rows.last().map(|r| r.id) else {
                return Ok(None);
            };
            let chunk = render(format, &entries(&db, rows).await?);
            Ok(Some((Bytes::from(chunk), (Some(last), finished))))
        }
    });
    let body = Body::from_stream(futures_util::stream::iter(header).chain(batches));
    let (content_type, ext) = match format {
        ExportFormat::Ndjson => ("application/x-ndjson", "ndjson"),
        ExportFormat::Csv => ("text/csv; charset=utf-8", "csv"),
    };
    let filename = format!(
        "attachment; filename=\"oxidocket-audit-{}.{ext}\"",
        Utc::now().format("%Y%m%dT%H%M%SZ")
    );
    let mut res = body.into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(v) = HeaderValue::from_str(&filename) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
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
    _admin: AdminUser,
) -> ApiResult<Json<AuditFacets>> {
    // Both columns are indexed, so these are index-only scans.
    let actions = sqlx::query_as(
        "SELECT action AS value, count(*) AS count FROM audit_log
          GROUP BY action ORDER BY count(*) DESC, action",
    )
    .fetch_all(&state.db)
    .await?;
    let target_types = sqlx::query_as(
        "SELECT target_type AS value, count(*) AS count FROM audit_log
          GROUP BY target_type ORDER BY count(*) DESC, target_type",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(AuditFacets {
        actions,
        target_types,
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

    #[test]
    fn summaries_name_who_and_whom() {
        let alice = UserRef {
            id: Uuid::nil(),
            username: "alice".into(),
            display_name: "Alice".into(),
            avatar_url: None,
        };
        let say = |actor, subject, about_self, action, data: Value| {
            summarize(&Summary {
                actor,
                subject,
                about_self,
                action,
                data: &data,
            })
        };
        assert_eq!(
            say(
                Some(&alice),
                None,
                false,
                "instance.settings_update",
                json!({"changes": {"banner": {}, "logo_url": {}}})
            ),
            "alice changed instance settings (banner, logo_url)"
        );
        assert_eq!(
            say(
                Some(&alice),
                Some("bob"),
                false,
                "user.sessions_revoke",
                json!({})
            ),
            "alice signed bob out everywhere"
        );
        assert_eq!(
            say(
                Some(&alice),
                Some("alice"),
                true,
                "user.update",
                json!({"changes": {"display_name": 1}})
            ),
            "alice updated their profile (display_name)"
        );
        assert_eq!(
            say(None, Some("bob"), false, "auth.login_failed", json!({})),
            "Someone failed to sign in as bob"
        );
        assert_eq!(
            say(None, None, false, "auth.login_failed", json!({})),
            "Someone failed to sign in as an unknown account"
        );
        assert_eq!(
            say(
                Some(&alice),
                None,
                false,
                "job.retry",
                json!({"kind": "export.project"})
            ),
            "alice retried a job (export.project)"
        );
        assert_eq!(
            say(Some(&alice), None, false, "widget.frob", json!({})),
            "alice performed widget.frob"
        );
    }
}
