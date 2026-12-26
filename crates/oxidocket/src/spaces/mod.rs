// SPDX-License-Identifier: MPL-2.0

//! Personal spaces: a project of pages that belongs to one person.
//!
//! It is a row in `projects` with `kind = 'personal'`, so pages, their events
//! and the people it is shared with (`project_members`) work as in a project.
//! It is not a project to anything else: `work::access::project` does not find
//! it, and lists of projects leave it out. Its key is internal; a space is
//! known by its id and its name ([`names`]).
//!
//! * Who may do what: the SQL function `project_role_of` (migration 1003).
//! * [`store`]: read, create, change and share a space.
//! * [`import`]: spaces from an archive.
//! * [`admin`]: what administrators can do: list spaces, open one for an hour
//!   (its owner is told), and give one whose owner is gone to someone else.
//!
//! **Locks.** People by id, then the project, then `space_names`.

pub mod admin;
pub mod import;
pub mod names;
pub mod store;

use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

pub use names::open_name;

use crate::{
    audit,
    coord::events::{Event, Events},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// Who changes a space, and with what: inside the transaction of the change.
pub struct Writer<'c> {
    pub conn: &'c mut PgConnection,
    pub events: &'c Events,
    pub secret: &'c SecretKey,
}

impl Writer<'_> {
    /// Record a change in the audit log. `data` must not hold a name.
    async fn audit(
        &mut self,
        actor: audit::Actor,
        action: &'static str,
        space: Uuid,
        data: Value,
    ) -> ApiResult<()> {
        let entry = audit::Entry {
            project_id: Some(space),
            ..actor.entry(action, "space", &space, data)
        };
        audit::record(&mut *self.conn, entry).await?;
        Ok(())
    }

    /// Tell a person's open tabs that their list of spaces, or one in it,
    /// changed.
    pub async fn tell(&mut self, person: Uuid, space: Uuid) -> ApiResult<()> {
        let event = Event::new(
            format!("user:{person}"),
            "space.updated",
            json!({ "space_id": space }),
        );
        self.events.publish(&mut *self.conn, &event).await?;
        Ok(())
    }

    /// Announce a change to the people in the space. Streams check at once
    /// whether they may still follow it.
    async fn announce(&mut self, space: Uuid, fields: &[&str]) -> ApiResult<()> {
        let data = json!({ "id": space, "fields": fields });
        crate::work::publish_project(self.conn, self.events, space, "project.updated", data).await
    }
}

/// Whether the instance has them switched on.
pub async fn is_on(conn: &mut PgConnection) -> ApiResult<bool> {
    Ok(sqlx::query_scalar("SELECT personal_spaces_on()")
        .fetch_one(conn)
        .await?)
}

/// 409 `personal_spaces_off` while the instance has them switched off.
async fn ensure_on(conn: &mut PgConnection) -> ApiResult<()> {
    if is_on(conn).await? {
        Ok(())
    } else {
        Err(ApiError::ConflictOf(
            "personal_spaces_off",
            "personal spaces are switched off on this instance".into(),
        ))
    }
}

/// Housekeeping.
pub async fn prune<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<()> {
    names::prune(db).await
}
