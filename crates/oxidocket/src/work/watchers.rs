// SPDX-License-Identifier: MPL-2.0

//! Issue watchers. Reporters and assignees are added automatically.

use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::publish_issue;
use crate::{
    coord::events::Events,
    crypto::SecretKey,
    error::ApiResult,
    users::{self, UserRef, name::SealedNames},
};

pub async fn list<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    issue_id: Uuid,
) -> ApiResult<Vec<UserRef>> {
    let rows: Vec<SealedNames> = sqlx::query_as(
        "SELECT u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct
           FROM issue_watchers w JOIN users u ON u.id = w.user_id
          WHERE w.issue_id = $1",
    )
    .bind(issue_id)
    .fetch_all(db)
    .await?;
    Ok(users::refs_in_display_order(key, &rows))
}

/// Add a watcher without publishing (used inside other changes). Returns
/// whether the user was newly added.
pub async fn add_silently(
    conn: &mut PgConnection,
    issue_id: Uuid,
    user_id: Uuid,
) -> ApiResult<bool> {
    Ok(sqlx::query(
        "INSERT INTO issue_watchers (issue_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(issue_id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?
    .rows_affected()
        > 0)
}

pub async fn add(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    issue_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    if add_silently(conn, issue_id, user_id).await? {
        publish_issue(
            conn,
            events,
            project_id,
            issue_id,
            "watcher.added",
            json!({ "issue_id": issue_id, "user_id": user_id }),
        )
        .await?;
    }
    Ok(())
}

pub async fn remove(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    issue_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    let removed = sqlx::query("DELETE FROM issue_watchers WHERE issue_id = $1 AND user_id = $2")
        .bind(issue_id)
        .bind(user_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if removed > 0 {
        publish_issue(
            conn,
            events,
            project_id,
            issue_id,
            "watcher.removed",
            json!({ "issue_id": issue_id, "user_id": user_id }),
        )
        .await?;
    }
    Ok(())
}
