//! Field-level issue history, and the activity feed (history merged with
//! comments in time order).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{issues::Issue, projects::Viewer};
use crate::{
    crypto::SecretKey,
    error::ApiResult,
    users::{self, UserRef},
};

/// Issue fields whose changes are recorded (JSON names of [`Issue`]).
pub const TRACKED_FIELDS: [&str; 10] = [
    "summary",
    "description",
    "type",
    "status",
    "priority",
    "assignee",
    "labels",
    "due_date",
    "estimate",
    "parent",
];

/// What is stored of a field's value: a person by id only. Imports use it
/// too, so an archive cannot put a name into the database through history.
pub fn recorded(field: &str, value: &Value) -> Value {
    if field == PERSON_FIELD {
        return value
            .get("id")
            .map_or(Value::Null, |id| serde_json::json!({ "id": id }));
    }
    value.clone()
}

/// The tracked field whose values are people.
const PERSON_FIELD: &str = "assignee";

pub async fn record(
    conn: &mut PgConnection,
    actor: Uuid,
    issue_id: Uuid,
    field: &str,
    old: &Value,
    new: &Value,
) -> ApiResult<()> {
    sqlx::query(
        // clock_timestamp(), not now(): a transaction that waited for a lock
        // records when the change happened, so history replays in order.
        "INSERT INTO issue_history (issue_id, actor_id, at, field, old_value, new_value)
         VALUES ($1, $2, clock_timestamp(), $3, $4, $5)",
    )
    .bind(issue_id)
    .bind(actor)
    .bind(field)
    .bind(old)
    .bind(new)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Record every tracked field that differs between two snapshots of an issue.
/// References (type, status, parent) are stored as their embedded objects, so
/// history keeps their names as they were at the time. A person (the assignee)
/// is stored by id only: names are personal data and are encrypted, so the
/// feed looks them up when it is read ([`activity`]), which also shows a
/// rename.
pub async fn record_changes(
    conn: &mut PgConnection,
    actor: Uuid,
    before: &Issue,
    after: &Issue,
) -> ApiResult<Vec<&'static str>> {
    let (b, a) = (
        serde_json::to_value(before).unwrap_or_default(),
        serde_json::to_value(after).unwrap_or_default(),
    );
    let changed: Vec<&'static str> = TRACKED_FIELDS
        .into_iter()
        .filter(|f| b[f] != a[f])
        .collect();
    for field in &changed {
        record(
            conn,
            actor,
            after.id,
            field,
            &recorded(field, &b[field]),
            &recorded(field, &a[field]),
        )
        .await?;
    }
    Ok(changed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ActivityKind {
    /// The issue was created (`actor` is the reporter).
    Created,
    Change,
    Comment,
}

/// One entry of an issue's activity feed.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Activity {
    pub kind: ActivityKind,
    /// Opaque: history entry id, comment id, or all zeros for `created`.
    pub id: String,
    pub at: DateTime<Utc>,
    pub actor: Option<UserRef>,
    /// For `change`: the field that changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Value>,
    /// For `comment`: the Markdown body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct Row {
    kind: ActivityKind,
    id: String,
    at: DateTime<Utc>,
    actor_id: Option<Uuid>,
    actor_username_ct: Option<Vec<u8>>,
    actor_display_name_ct: Option<Vec<u8>>,
    actor_avatar_url_ct: Option<Vec<u8>>,
    field: Option<String>,
    old_value: Option<Value>,
    new_value: Option<Value>,
    body: Option<String>,
    updated_at: Option<DateTime<Utc>>,
}

/// Activity in time order, after the `(at, id)` cursor, at most `limit + 1`
/// rows. Link changes to issues `viewer` cannot see are left out.
pub async fn activity(
    db: &PgPool,
    key: &SecretKey,
    viewer: Viewer,
    issue_id: Uuid,
    after: Option<(DateTime<Utc>, String)>,
    limit: u32,
) -> ApiResult<Vec<Activity>> {
    let (after_at, after_id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT * FROM (
         SELECT 'created' AS kind, lpad('0', 20, '0') AS id, i.created_at AS at,
                i.reporter_id AS actor_id, u.username_ct AS actor_username_ct,
                u.display_name_ct AS actor_display_name_ct, u.avatar_url_ct AS actor_avatar_url_ct,
                NULL::text AS field, NULL::jsonb AS old_value, NULL::jsonb AS new_value,
                NULL::text AS body, NULL::timestamptz AS updated_at
           FROM issues i LEFT JOIN users u ON u.id = i.reporter_id
          WHERE i.id = $1
      UNION ALL
         SELECT 'change', lpad(h.id::text, 20, '0'), h.at, h.actor_id,
                u.username_ct, u.display_name_ct, u.avatar_url_ct,
                h.field, h.old_value, h.new_value, NULL, NULL
           FROM issue_history h LEFT JOIN users u ON u.id = h.actor_id
          WHERE h.issue_id = $1
            -- Link entries name another issue: hide those the viewer cannot see.
            AND (h.field <> 'links' OR EXISTS (
                 SELECT 1 FROM issues o
                  WHERE o.id = (COALESCE(NULLIF(h.new_value, 'null'::jsonb), h.old_value)
                                ->> 'issue_id')::uuid
                    AND project_role_of($5, o.project_id) IS NOT NULL))
      UNION ALL
         SELECT 'comment', c.id::text, c.created_at, c.author_id,
                u.username_ct, u.display_name_ct, u.avatar_url_ct,
                NULL, NULL, NULL, c.body, c.updated_at
           FROM comments c LEFT JOIN users u ON u.id = c.author_id
          WHERE c.issue_id = $1
     ) a
     WHERE $2::timestamptz IS NULL OR (a.at, a.id) > ($2, $3)
     ORDER BY a.at, a.id
     LIMIT $4",
    )
    .bind(issue_id)
    .bind(after_at)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .bind(viewer.user_id)
    .fetch_all(db)
    .await?;
    // People are recorded by id: show them as they are now.
    let person_ids: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.field.as_deref() == Some(PERSON_FIELD))
        .flat_map(|r| [&r.old_value, &r.new_value])
        .filter_map(|v| v.as_ref()?.get("id")?.as_str()?.parse().ok())
        .collect();
    let people = users::refs_by_ids(db, key, &person_ids).await?;
    Ok(rows
        .into_iter()
        .map(|mut r| {
            if r.field.as_deref() == Some(PERSON_FIELD) {
                for v in [&mut r.old_value, &mut r.new_value] {
                    let id = v
                        .as_ref()
                        .and_then(|v| v.get("id")?.as_str()?.parse::<Uuid>().ok());
                    if let Some(person) = id.and_then(|id| people.get(&id)) {
                        *v = serde_json::to_value(person).ok();
                    }
                }
            }
            r
        })
        .map(|r| Activity {
            kind: r.kind,
            actor: users::user_ref(
                key,
                r.actor_id,
                r.actor_username_ct,
                r.actor_display_name_ct,
                r.actor_avatar_url_ct,
            ),
            edited_at: r
                .updated_at
                .filter(|u| r.kind == ActivityKind::Comment && *u > r.at),
            id: r.id,
            at: r.at,
            field: r.field,
            old: r.old_value,
            new: r.new_value,
            body: r.body,
        })
        .collect())
}
