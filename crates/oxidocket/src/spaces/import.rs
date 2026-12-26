// SPDX-License-Identifier: MPL-2.0

//! Personal spaces from an archive: a new row, with its id and times as they
//! were. Who may get one is decided in `portability::plan_spaces`.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Writer, admin, names, store};
use crate::{
    audit::Actor,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    notifications,
    users::name::username_index,
    work::projects::Visibility,
};

#[derive(Debug)]
pub struct ImportedSpace {
    pub id: Uuid,
    pub owner: Option<Uuid>,
    pub name: String,
    pub visibility: Visibility,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Whether a space of `owner` (`None`: of nobody, or of someone who gets an
/// account) can have this name.
pub async fn name_is_free(
    conn: &mut PgConnection,
    key: &SecretKey,
    name: &str,
    owner: Option<Uuid>,
) -> ApiResult<bool> {
    if !names::errors(name).is_empty() {
        return Ok(false);
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM space_names n WHERE name_bidx = $1 AND NOT name_open_to(n, $2))",
    )
    .bind(username_index(key, name).as_slice())
    .bind(owner)
    .fetch_one(conn)
    .await?;
    Ok(!taken)
}

/// Add a space. If its name is not free, it is named after its owner.
pub async fn insert(
    w: &mut Writer<'_>,
    by: Uuid,
    import_id: Uuid,
    s: ImportedSpace,
) -> ApiResult<()> {
    let times = Some((s.created_at, s.updated_at));
    if !store::insert(w.conn, s.id, s.owner, s.visibility, times).await? {
        return Err(ApiError::conflict(
            "the owner of a personal space got another one meanwhile",
        ));
    }
    let named = names::errors(&s.name).is_empty()
        && names::set(w.conn, w.secret, s.id, s.owner, &s.name).await?;
    if !named {
        admin::rename_after(w, s.id, s.owner).await?;
    }
    let data = json!({ "import_id": import_id });
    w.audit(Actor::User(by), "space.import", s.id, data).await?;
    if let Some(owner) = s.owner {
        w.tell(owner, s.id).await?;
        if owner != by {
            notifications::space_imported(w.conn, w.events, owner, by, s.id).await?;
        }
    }
    Ok(())
}
