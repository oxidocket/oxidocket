// SPDX-License-Identifier: MPL-2.0

//! Pages: a tree of Markdown documents in a project, with versions and a
//! trash.
//!
//! * [`access`]: who may see or change a page, and the one gate every write
//!   goes through ([`access::begin`]).
//! * [`cards`]: a page as other screens show it.
//! * [`paths`]: slugs, short ids and the addresses of pages.
//! * [`store`]: read, create and edit; [`store::save_text`] is where every
//!   title and body is written.
//! * [`tree`]: siblings, ranks, slugs and subtrees.
//! * [`moves`], [`trash`], [`versions`].
//!
//! **Locks.** Every write holds the lock of the page's project (a move to
//! another project holds both, taken in the order of their ids), then touches
//! pages, then the values of `crate::pi`. So the shape of a tree, its slugs
//! and its ranks have one writer at a time, and what a write checked stays
//! true until it commits.

pub mod access;
pub mod cards;
pub mod import;
pub mod moves;
pub mod paths;
pub mod store;
pub mod trash;
pub mod tree;
pub mod versions;

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    audit,
    coord::events::Events,
    crypto::SecretKey,
    error::ApiResult,
    work::{publish_item, publish_project},
};

/// Characters in a body.
pub const MAX_BODY: usize = 200_000;
/// Characters in a title.
pub const MAX_TITLE: usize = 255;
/// Levels of a tree: a top-level page is the first.
pub const MAX_DEPTH: usize = 20;
/// Pages in a project, trashed ones included: the tree is sent whole.
pub const MAX_PAGES: i64 = 10_000;
/// The newest versions of a page, kept however old they are. A save deletes
/// those beyond that are also older than [`VERSION_DAYS`], so many quick saves
/// cannot push out a page's history.
pub const MAX_VERSIONS: i32 = 1_000;
/// Days every version is kept.
pub const VERSION_DAYS: i32 = 30;
/// The most versions a save looks at to delete them, oldest first: others wait
/// for its lock. Each save adds one, so what is due is soon gone.
const PRUNE_LIMIT: i64 = 100;

/// Bytes that the page texts of a project may take, versions and trash
/// included.
pub const MAX_TEXT: i64 = 2 << 30;

pub fn page_topic(page_id: Uuid) -> String {
    format!("page:{page_id}")
}

/// Who writes, and with what: inside the transaction of the write.
pub struct Writer<'c> {
    pub conn: &'c mut PgConnection,
    pub events: &'c Events,
    pub secret: &'c SecretKey,
    /// `None`: the server itself (the purge).
    pub actor: Option<Uuid>,
}

impl Writer<'_> {
    /// Announce a change on the page's and its project's topics. `data` has
    /// ids and the names of fields, never a title or a slug.
    async fn publish(
        &mut self,
        project_id: Uuid,
        page_id: Uuid,
        kind: &str,
        data: Value,
    ) -> ApiResult<()> {
        let data = self.event_data(project_id, page_id, data);
        let topic = page_topic(page_id);
        publish_item(self.conn, self.events, topic, project_id, kind, data).await
    }

    /// Announce a change to the followers of a project only.
    async fn publish_to_project(
        &mut self,
        project_id: Uuid,
        page_id: Uuid,
        kind: &str,
        data: Value,
    ) -> ApiResult<()> {
        let data = self.event_data(project_id, page_id, data);
        publish_project(self.conn, self.events, project_id, kind, data).await
    }

    fn event_data(&self, project_id: Uuid, page_id: Uuid, mut data: Value) -> Value {
        data["project_id"] = project_id.to_string().into();
        data["page_id"] = page_id.to_string().into();
        data["actor_id"] = self.actor.map(|id| id.to_string()).into();
        data
    }

    /// `data` must not hold a title or a slug: administrators read the log,
    /// also of pages they cannot open. For a page in a personal space nothing
    /// says which one it was: with `pi::admin::find`, its id would tell whose
    /// private page holds an address.
    async fn audit(
        &mut self,
        action: &'static str,
        project_id: Uuid,
        page_id: Uuid,
        mut data: Value,
    ) -> ApiResult<()> {
        let in_a_space: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND kind = 'personal')",
        )
        .bind(project_id)
        .fetch_one(&mut *self.conn)
        .await?;
        let (target_type, target_id) = if in_a_space {
            ("space", project_id)
        } else {
            ("page", page_id)
        };
        if let (true, Some(data)) = (in_a_space, data.as_object_mut()) {
            data.remove("short_id");
        }
        audit::record(
            &mut *self.conn,
            audit::Entry {
                actor_id: self.actor,
                action,
                target_type,
                target_id: target_id.to_string(),
                project_id: Some(project_id),
                data,
            },
        )
        .await?;
        Ok(())
    }
}
