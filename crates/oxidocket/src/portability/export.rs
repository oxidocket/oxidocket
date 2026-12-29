// SPDX-License-Identifier: MPL-2.0

//! Export: stream a consistent snapshot of some projects (or the instance)
//! into a `.tar.zst` stored in the chunk table, in bounded memory.
//!
//! Two passes over one `REPEATABLE READ` snapshot: the first measures each
//! file (size, line count, SHA-256) so the manifest can come first; the
//! second writes the archive, and fails if any file differs from what the
//! first pass measured. Rows are fetched in batches with `ORDER BY` matching
//! `Dataset::sort`; encoding, hashing and compression run on blocking
//! threads.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, postgres::PgRow};
use uuid::Uuid;

use super::{
    Heartbeat, Limits, blocking,
    codec::{self, MemberStats, Packer},
    export_limit,
    format::{
        AccountRecord, AttachmentDataRecord, AttachmentRecord, CommentRecord, Entity, FileEntry,
        FilterStarRecord, HistoryRecord, Includes, IssueRecord, IssueTypeRecord, LinkRecord,
        MANIFEST, MemberRecord, NotificationSettingsRecord, PageRecord, PageVersionRecord,
        ProjectRecord, ProviderRecord, SavedFilterRecord, Scope, ScopeKind, SettingsRecord,
        SpaceRecord, StatusRecord, TransitionRecord, UserRecord, WatcherRecord, Weight,
    },
    io_err,
    sealed::{self, Sealer},
    store::{self, NewArchive},
};
use crate::{
    admin::settings::Settings,
    agile::import::{self as agile_import, AgileData},
    attachments,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi, spaces,
    state::AppState,
    users,
    work::projects::Visibility,
};

/// The export job's payload (ids and flags only: it is shown to the requester).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportJob {
    pub scope: ScopeKind,
    /// Project scope: the projects exported together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_ids: Vec<Uuid>,
    /// Space scope: the personal space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<Uuid>,
    /// User emails (project scope: a matching hint for the importer).
    pub include_emails: bool,
    /// Password hashes (instance scope, explicit admin opt-in).
    pub include_password_hashes: bool,
}

#[derive(Clone, sqlx::FromRow)]
struct UserRow {
    id: Uuid,
    username_ct: Vec<u8>,
    display_name_ct: Vec<u8>,
    email_ct: Option<Vec<u8>>,
    avatar_url_ct: Option<Vec<u8>>,
    auth_source: String,
    external_id_ct: Option<Vec<u8>>,
    is_admin: bool,
    is_active: bool,
    preferences: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_login_at: Option<DateTime<Utc>>,
    password_hash: Option<String>,
}

const USER_COLUMNS: &str = "id, username_ct, display_name_ct, email_ct, avatar_url_ct, auth_source,
    external_id_ct, is_admin, is_active, preferences, created_at, updated_at, last_login_at, password_hash";

impl UserRow {
    /// The archive carries the address in plaintext (users own their data; the
    /// archive is not the database), so it is decrypted here, only when asked for.
    fn into_record(self, req: &ExportJob, key: &SecretKey) -> ApiResult<UserRecord> {
        let instance = req.scope == ScopeKind::Instance;
        let names = users::reveal_names(
            key,
            &users::name::SealedNames {
                id: self.id,
                username_ct: Some(self.username_ct.clone()),
                display_name_ct: Some(self.display_name_ct.clone()),
                avatar_url_ct: self.avatar_url_ct.clone(),
            },
        )?;
        let email = match &self.email_ct {
            Some(ct) if req.include_emails => Some(users::reveal_email(key, self.id, ct)?),
            _ => None,
        };
        let external_id = match &self.external_id_ct {
            Some(ct) if instance => {
                Some(crate::users::external::open(key, self.id, ct).map_err(|e| {
                    ApiError::Internal(anyhow::anyhow!("user {}: stored external id: {e}", self.id))
                })?)
            }
            _ => None,
        };
        Ok(UserRecord {
            id: self.id,
            username: names.username,
            display_name: names.display_name,
            email,
            avatar_url: names.avatar_url,
            auth_source: instance.then_some(self.auth_source),
            external_id,
            account: instance.then(|| AccountRecord {
                is_admin: self.is_admin,
                is_active: self.is_active,
                preferences: self.preferences,
                created_at: self.created_at,
                updated_at: self.updated_at,
                last_login_at: self.last_login_at,
                password_hash: self.password_hash.filter(|_| req.include_password_hashes),
            }),
        })
    }
}

impl UserRow {
    /// Of the whole account, whatever the archive leaves out.
    fn sign_on_digest(self, key: &SecretKey) -> ApiResult<String> {
        let whole = ExportJob {
            scope: ScopeKind::Instance,
            project_ids: Vec::new(),
            space_id: None,
            include_emails: true,
            include_password_hashes: true,
        };
        Ok(sealed::sign_on_digest(key, &self.into_record(&whole, key)?))
    }
}

/// Those of `people` whose account here is from an import, with their
/// [`sealed::sign_on_digest`].
pub(super) async fn imported_accounts(
    conn: &mut PgConnection,
    key: &SecretKey,
    people: &[Uuid],
) -> ApiResult<HashMap<Uuid, String>> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE id = ANY($1) AND imported");
    let rows: Vec<UserRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(people)
        .fetch_all(conn)
        .await?;
    rows.into_iter()
        .map(|r| Ok((r.id, r.sign_on_digest(key)?)))
        .collect()
}

#[derive(sqlx::FromRow)]
struct SpaceRow {
    id: Uuid,
    name_ct: Option<Vec<u8>>,
    owner_id: Option<Uuid>,
    visibility: Visibility,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl SpaceRow {
    fn into_record(self, key: &SecretKey) -> SpaceRecord {
        SpaceRecord {
            id: self.id,
            name: spaces::open_name(key, self.id, self.name_ct.as_deref()),
            owner_id: self.owner_id,
            visibility: self.visibility,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct FileRow {
    id: Uuid,
    project_id: Uuid,
    content_id: Uuid,
    uploaded_by: Option<Uuid>,
    name_ct: Vec<u8>,
    size_bytes: i64,
    sha256: String,
    created_at: DateTime<Utc>,
}

impl FileRow {
    fn into_record(self, key: &SecretKey) -> ApiResult<AttachmentRecord> {
        let name = attachments::name::NAME
            .open(key, self.id, &self.name_ct)
            .map_err(anyhow::Error::from)?;
        Ok(AttachmentRecord {
            id: self.id,
            project_id: self.project_id,
            content_id: self.content_id,
            uploaded_by: self.uploaded_by,
            name,
            size_bytes: self.size_bytes,
            sha256: self.sha256,
            created_at: self.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ChunkRow {
    content_id: Uuid,
    seq: i32,
    data: Vec<u8>,
}

impl ChunkRow {
    fn into_record(self, key: &SecretKey) -> ApiResult<AttachmentDataRecord> {
        let data = attachments::store::CHUNKS
            .open(key, self.content_id, self.seq, &self.data)
            .map_err(anyhow::Error::from)?;
        Ok(AttachmentDataRecord {
            content_id: self.content_id,
            seq: self.seq,
            data,
        })
    }
}

#[derive(sqlx::FromRow)]
struct SettingsRow {
    settings: Value,
    local_login_enabled: bool,
}

impl From<SettingsRow> for SettingsRecord {
    /// The normalized document, so a restore (which saves it normalized)
    /// exports byte-identically.
    fn from(r: SettingsRow) -> Self {
        Self {
            settings: Value::Object(Settings::from_stored(&r.settings).0.to_map()),
            local_login_enabled: r.local_login_enabled,
        }
    }
}

/// What is in the exported projects. Ids, not subqueries: right after an import
/// PostgreSQL could compare each row with every issue, page or file (see
/// docs/ARCHITECTURE.md, Database).
#[derive(Default)]
struct Contained {
    issues: Vec<Uuid>,
    /// In the trash or not.
    pages: Vec<Uuid>,
    /// Those that a text refers to. Only the person who uploaded one may know the
    /// name and content of any other, and it is deleted after a while.
    files: Vec<Uuid>,
    contents: Vec<Uuid>,
}

impl Contained {
    async fn of(read: &mut PgConnection, projects: &[Uuid]) -> sqlx::Result<Self> {
        let issues = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = ANY($1)")
            .persistent(false)
            .bind(projects)
            .fetch_all(&mut *read)
            .await?;
        let pages = sqlx::query_scalar("SELECT id FROM pages WHERE project_id = ANY($1)")
            .persistent(false)
            .bind(projects)
            .fetch_all(&mut *read)
            .await?;
        let mut files: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, content_id FROM attachments WHERE project_id = ANY($1) AND state = 'ready'",
        )
        .persistent(false)
        .bind(projects)
        .fetch_all(&mut *read)
        .await?;
        let ids: Vec<Uuid> = files.iter().map(|f| f.0).collect();
        let used = attachments::store::referred_to(&mut *read, &ids).await?;
        files.retain(|(id, _)| used.contains(id));
        let (files, contents) = files.into_iter().unzip();
        Ok(Self {
            issues,
            pages,
            files,
            contents,
        })
    }
}

/// Every user the exported projects (`$1`), their issues (`$2`), pages (`$3`)
/// and files (`$4`) refer to (outside history values).
const REFERENCED_USERS: &str = "SELECT coalesce(array_agg(DISTINCT u), '{}') FROM (
     SELECT lead_id AS u FROM projects WHERE id = ANY($1)
     UNION ALL SELECT created_by FROM projects WHERE id = ANY($1) AND kind = 'team'
     UNION ALL SELECT owner_id FROM projects WHERE id = ANY($1)
     UNION ALL SELECT user_id FROM project_members WHERE project_id = ANY($1)
     UNION ALL SELECT assignee_id FROM issues WHERE project_id = ANY($1)
     UNION ALL SELECT reporter_id FROM issues WHERE project_id = ANY($1)
     UNION ALL SELECT author_id FROM comments WHERE issue_id = ANY($2)
     UNION ALL SELECT created_by FROM issue_links
                WHERE source_id = ANY($2) AND target_id = ANY($2)
     UNION ALL SELECT user_id FROM issue_watchers WHERE issue_id = ANY($2)
     UNION ALL SELECT actor_id FROM issue_history WHERE issue_id = ANY($2)
     UNION ALL SELECT uploaded_by FROM attachments WHERE id = ANY($4)
     UNION ALL SELECT created_by FROM pages WHERE project_id = ANY($1)
     UNION ALL SELECT updated_by FROM pages WHERE project_id = ANY($1)
     UNION ALL SELECT deleted_by FROM pages WHERE project_id = ANY($1)
     UNION ALL SELECT author_id FROM page_versions WHERE page_id = ANY($3)
     UNION ALL SELECT created_by FROM boards WHERE project_id = ANY($1)
     UNION ALL SELECT created_by FROM sprints WHERE project_id = ANY($1)
     UNION ALL SELECT owner_id FROM saved_filters
                WHERE visibility = 'project' AND project_id = ANY($1)
     UNION ALL SELECT s.user_id FROM saved_filter_stars s JOIN saved_filters f ON f.id = s.filter_id
                WHERE f.visibility = 'project' AND f.project_id = ANY($1)
 ) x WHERE u IS NOT NULL";

/// Where encoded lines go: measured (pass 1) or packed (pass 2).
enum Sink {
    Measure(MemberStats),
    Pack(Box<Packer>),
}

impl Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<Vec<Vec<u8>>> {
        match self {
            Self::Measure(stats) => {
                stats.write(data);
                Ok(Vec::new())
            }
            Self::Pack(packer) => {
                packer.write(data)?;
                packer.take_chunks()
            }
        }
    }
}

fn encode<T: Serialize>(rows: &[T]) -> Vec<u8> {
    let mut buf = Vec::new();
    for row in rows {
        super::format::line(row, &mut buf);
    }
    buf
}

/// The output side of a pass: the sink and (pass 2) the chunk writer.
struct Out<'a> {
    write: Option<&'a mut PgConnection>,
    key: &'a SecretKey,
    archive_id: Uuid,
    seq: i32,
    sink: Option<Sink>,
    /// While a personal space is written into a full-instance archive.
    sealer: Option<Sealer>,
    /// Records in the spaces written so far (see `Sealer::remembered`).
    in_spaces: u64,
}

impl Out<'_> {
    /// Encode a batch on a blocking thread and store the finished chunks.
    async fn flush<T: Serialize + Send + 'static>(&mut self, rows: Vec<T>) -> ApiResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut sink = self
            .sink
            .take()
            .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("no sink")))?;
        let mut sealer = self.sealer.take();
        let (sink, sealer, chunks) = blocking(move || {
            let mut buf = encode(&rows);
            if let Some(sealer) = &mut sealer {
                buf = encode(&sealer.write(&buf));
            }
            let chunks = sink.write(&buf).map_err(io_err)?;
            Ok((sink, sealer, chunks))
        })
        .await?;
        self.sink = Some(sink);
        self.sealer = sealer;
        self.store(chunks).await
    }

    async fn store(&mut self, chunks: Vec<Vec<u8>>) -> ApiResult<()> {
        if let Some(conn) = self.write.as_deref_mut() {
            for c in chunks {
                store::put_chunk(conn, self.key, self.archive_id, self.seq, &c).await?;
                self.seq += 1;
            }
        }
        Ok(())
    }
}

/// Rows per encoded batch. Small batches keep memory flat: with 256 rows of
/// 100 KB descriptions the allocator retained ~700 MB across batches
/// (measured); with 16 an export of a 378 MB project peaks near 115 MB.
const BATCH: usize = 16;
/// …or fewer, once they hold this much (a few huge history values).
const BATCH_BYTES: usize = 2 << 20;

/// Stream rows of `sql` (bound to `$1` when `bind` is given) into `out`.
async fn rows<T, R>(
    read: &mut PgConnection,
    sql: String,
    bind: Option<&[Uuid]>,
    out: &mut Out<'_>,
    map: impl Fn(T) -> R,
) -> ApiResult<()>
where
    T: for<'r> sqlx::FromRow<'r, PgRow> + Send + Unpin,
    R: Serialize + Weight + Send + 'static,
{
    rows_try(read, sql, bind, out, |row| Ok(map(row))).await
}

/// [`rows`] for a mapping that can fail (decrypting a column).
async fn rows_try<T, R>(
    read: &mut PgConnection,
    sql: String,
    bind: Option<&[Uuid]>,
    out: &mut Out<'_>,
    map: impl Fn(T) -> ApiResult<R>,
) -> ApiResult<()>
where
    T: for<'r> sqlx::FromRow<'r, PgRow> + Send + Unpin,
    R: Serialize + Weight + Send + 'static,
{
    let mut query = sqlx::query_as::<_, T>(sqlx::AssertSqlSafe(sql));
    if let Some(ids) = bind {
        query = query.persistent(false).bind(ids.to_vec());
    }
    let mut stream = query.fetch(&mut *read);
    let (mut batch, mut bytes) = (Vec::with_capacity(BATCH), 0);
    while let Some(row) = stream.try_next().await? {
        let row = map(row)?;
        bytes += row.weight();
        batch.push(row);
        if batch.len() >= BATCH || bytes >= BATCH_BYTES {
            out.flush(std::mem::replace(&mut batch, Vec::with_capacity(BATCH)))
                .await?;
            bytes = 0;
        }
    }
    drop(stream);
    out.flush(batch).await
}

/// A record read together with the personal values its texts point at (see
/// `crate::pi`): the archive carries the texts as written, and a snapshot
/// export cannot query while it streams, so each row brings its values.
#[derive(sqlx::FromRow)]
struct Tokenised<T> {
    #[sqlx(flatten)]
    rec: T,
    pi: Value,
    pi_owner: String,
}

impl<T> Tokenised<T> {
    /// `columns` and `fill` name the texts of the record: `fill` pushes each
    /// into the batch with `owner(column)`.
    fn open(
        mut self,
        key: &SecretKey,
        table: &'static str,
        fill: impl for<'a> FnOnce(&'a mut T, &mut pi::Batch<'a>, &dyn Fn(&'static str) -> pi::Owner),
    ) -> T {
        let known = pi::Known::from_json(key, &self.pi);
        let mut batch = pi::Batch::new();
        let owner_id = self.pi_owner.clone();
        fill(&mut self.rec, &mut batch, &|column| {
            pi::Owner::new(table, &owner_id, column)
        });
        batch.apply(&known);
        self.rec
    }
}

/// `SELECT` columns for [`Tokenised`]: the values of row `id` of `table`.
/// `columns` are its tokenised text columns.
fn tokens(table: &str, id: &str, columns: &[&str]) -> String {
    format!(
        "{}, ({id})::text AS pi_owner",
        pi::Known::select_sql(table, id, columns)
    )
}

/// What to export, fixed at the start of the snapshot.
struct Plan<'a> {
    req: &'a ExportJob,
    key: &'a SecretKey,
    projects: Vec<Uuid>,
    contained: Contained,
    users: Vec<Uuid>,
    /// Full-instance scope: the personal spaces and their owners.
    spaces: Vec<(Uuid, Option<Uuid>)>,
    /// Boards and sprints of the exported projects (read once, in the
    /// agile team's canonical order).
    agile: AgileData,
}

/// Stream one entity's file (in canonical order) into `out`.
#[allow(clippy::too_many_lines)] // one arm per entity file
async fn entity(
    read: &mut PgConnection,
    out: &mut Out<'_>,
    e: Entity,
    p: &Plan<'_>,
) -> ApiResult<()> {
    let instance = p.req.scope == ScopeKind::Instance;
    let ids = Some(p.projects.as_slice());
    let issues = Some(p.contained.issues.as_slice());
    let pages = Some(p.contained.pages.as_slice());
    let files = Some(p.contained.files.as_slice());
    let contents = Some(p.contained.contents.as_slice());
    match e {
        Entity::Users => {
            let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE id = ANY($1) ORDER BY id");
            rows_try(read, sql, Some(&p.users), out, |r: UserRow| {
                r.into_record(p.req, p.key)
            })
            .await
        }
        Entity::Settings if instance => {
            let sql = "SELECT s.settings, a.local_login_enabled FROM instance_settings s, auth_settings a";
            rows(read, sql.to_owned(), None, out, |r: SettingsRow| {
                SettingsRecord::from(r)
            })
            .await
        }
        Entity::Providers if instance => {
            let sql = "SELECT id, kind, name, enabled, position, config, created_at, updated_at
                         FROM auth_providers ORDER BY id";
            rows(read, sql.to_owned(), None, out, |r: ProviderRecord| r).await
        }
        Entity::NotificationSettings if instance => {
            let sql =
                "SELECT user_id, mentioned, assigned, commented, updated, resolved, updated_at
                         FROM notification_settings WHERE user_id = ANY($1) ORDER BY user_id";
            rows(
                read,
                sql.to_owned(),
                Some(&p.users),
                out,
                |r: NotificationSettingsRecord| r,
            )
            .await
        }
        Entity::SealedSpaces if instance => {
            for (space, owner) in &p.spaces {
                sealed_space(read, out, p, *space, *owner).await?;
            }
            Ok(())
        }
        Entity::Settings
        | Entity::Providers
        | Entity::NotificationSettings
        | Entity::SealedSpaces => Ok(()),
        Entity::Spaces if instance => Ok(()),
        Entity::Spaces => {
            let sql = "SELECT p.id, n.name_ct, p.owner_id, p.visibility, p.created_at, p.updated_at
                         FROM projects p LEFT JOIN space_names n ON n.project_id = p.id
                        WHERE p.id = ANY($1) AND p.kind = 'personal'";
            rows(read, sql.to_owned(), ids, out, |r: SpaceRow| {
                r.into_record(p.key)
            })
            .await
        }
        Entity::Projects => {
            let sql = format!(
                "SELECT id, key, name, description, lead_id, visibility, color, icon, is_archived,
                        transitions_restricted, tickets_enabled, pages_enabled, tickets_public, pages_public, issue_seq, created_by, created_at, updated_at, {}
                   FROM projects WHERE id = ANY($1) AND kind = 'team' ORDER BY key COLLATE \"C\"",
                tokens("projects", "projects.id", &["description"])
            );
            rows(read, sql, ids, out, |r: Tokenised<ProjectRecord>| {
                r.open(p.key, "projects", |rec, batch, owner| {
                    batch.text(owner("description"), &mut rec.description);
                })
            })
            .await
        }
        Entity::Members => {
            let sql = "SELECT project_id, user_id, role, added_at FROM project_members
                        WHERE project_id = ANY($1) ORDER BY project_id, user_id";
            rows(read, sql.to_owned(), ids, out, |r: MemberRecord| r).await
        }
        Entity::IssueTypes => {
            let sql = "SELECT id, project_id, name, description, icon, color, level, position, created_at
                         FROM issue_types WHERE project_id = ANY($1) ORDER BY project_id, position, id";
            rows(read, sql.to_owned(), ids, out, |r: IssueTypeRecord| r).await
        }
        Entity::Statuses => {
            let sql = "SELECT id, project_id, name, category, color, position, created_at
                         FROM statuses WHERE project_id = ANY($1) ORDER BY project_id, position, id";
            rows(read, sql.to_owned(), ids, out, |r: StatusRecord| r).await
        }
        Entity::Transitions => {
            let sql = "SELECT project_id, from_status_id, to_status_id FROM workflow_transitions
                        WHERE project_id = ANY($1) ORDER BY project_id, from_status_id, to_status_id";
            rows(read, sql.to_owned(), ids, out, |r: TransitionRecord| r).await
        }
        Entity::Attachments => {
            let sql = "SELECT id, project_id, content_id, uploaded_by, name_ct, size_bytes, sha256, created_at
                   FROM attachments WHERE id = ANY($1) ORDER BY project_id, id";
            rows_try(read, sql.to_owned(), files, out, |r: FileRow| {
                r.into_record(p.key)
            })
            .await
        }
        Entity::Pages => {
            let sql = "SELECT id, short_id, project_id, parent_id, slug, slug_is_custom, rank, version,
                              created_by, updated_by, created_at, updated_at, deleted_at, deleted_by,
                              trash_root_id
                         FROM pages WHERE project_id = ANY($1) ORDER BY project_id, id";
            rows(read, sql.to_owned(), ids, out, |r: PageRecord| r).await
        }
        Entity::PageVersions => {
            let sql = format!(
                "SELECT id, page_id, version, title, body, author_id, created_at, {}
                   FROM page_versions WHERE page_id = ANY($1) ORDER BY page_id, version",
                tokens("page_versions", "page_versions.id", &["title", "body"])
            );
            rows(read, sql, pages, out, |r: Tokenised<PageVersionRecord>| {
                r.open(p.key, "page_versions", |rec, batch, owner| {
                    batch.text(owner("title"), &mut rec.title);
                    batch.text(owner("body"), &mut rec.body);
                })
            })
            .await
        }
        Entity::AttachmentData => {
            let sql = "SELECT content_id, seq, data FROM attachment_chunks
                  WHERE content_id = ANY($1)
                  ORDER BY content_id, seq";
            rows_try(read, sql.to_owned(), contents, out, |r: ChunkRow| {
                r.into_record(p.key)
            })
            .await
        }
        Entity::Issues => {
            let sql = format!(
                "SELECT id, project_id, number, type_id, status_id, summary, description, priority,
                        assignee_id, reporter_id, labels, due_date, estimate, parent_id, rank,
                        created_at, updated_at, resolved_at, {}
                   FROM issues WHERE project_id = ANY($1) ORDER BY project_id, number",
                tokens("issues", "issues.id", &["summary", "description"])
            );
            rows(read, sql, ids, out, |r: Tokenised<IssueRecord>| {
                r.open(p.key, "issues", |rec, batch, owner| {
                    batch.text(owner("summary"), &mut rec.summary);
                    batch.text(owner("description"), &mut rec.description);
                })
            })
            .await
        }
        Entity::Comments => {
            let sql = format!(
                "SELECT id, issue_id, author_id, body, created_at, updated_at, {} FROM comments
                  WHERE issue_id = ANY($1) ORDER BY issue_id, created_at, id",
                tokens("comments", "comments.id", &["body"])
            );
            rows(read, sql, issues, out, |r: Tokenised<CommentRecord>| {
                r.open(p.key, "comments", |rec, batch, owner| {
                    batch.text(owner("body"), &mut rec.body);
                })
            })
            .await
        }
        Entity::Links => {
            // Both ends must be exported; the rest are counted as dropped.
            let sql =
                "SELECT id, source_id, target_id, kind, created_by, created_at FROM issue_links
                  WHERE source_id = ANY($1) AND target_id = ANY($1) ORDER BY id";
            rows(read, sql.to_owned(), issues, out, |r: LinkRecord| r).await
        }
        Entity::Watchers => {
            let sql = "SELECT issue_id, user_id, added_at FROM issue_watchers
                  WHERE issue_id = ANY($1) ORDER BY issue_id, user_id";
            rows(read, sql.to_owned(), issues, out, |r: WatcherRecord| r).await
        }
        Entity::History => {
            // Insertion order breaks ties; imports re-insert in file order.
            let sql =
                format!(
                "SELECT issue_id, actor_id, at, field, old_value, new_value, {} FROM issue_history
                  WHERE issue_id = ANY($1) ORDER BY issue_id, at, id",
                tokens("issue_history", "issue_history.id", &["old_value", "new_value"])
            );
            rows(read, sql, issues, out, |r: Tokenised<HistoryRecord>| {
                r.open(p.key, "issue_history", |rec, batch, owner| {
                    for (column, value) in [
                        ("old_value", &mut rec.old_value),
                        ("new_value", &mut rec.new_value),
                    ] {
                        if let Some(value) = value {
                            batch.json(&owner(column), value);
                        }
                    }
                })
            })
            .await
        }
        Entity::Boards => cached(out, &p.agile.boards).await,
        Entity::BoardColumns => cached(out, &p.agile.columns).await,
        Entity::BoardRanks => cached(out, &p.agile.board_ranks).await,
        Entity::Sprints => cached(out, &p.agile.sprints).await,
        Entity::SprintIssues => cached(out, &p.agile.sprint_issues).await,
        Entity::SavedFilters => {
            let sql = format!(
                "SELECT id, owner_id, name, description, oql, visibility, project_id, created_at, updated_at, {}
                   FROM saved_filters WHERE {} ORDER BY id",
                tokens("saved_filters", "saved_filters.id", &["name", "description", "oql"]),
                filters_where(instance)
            );
            rows(read, sql, ids, out, |r: Tokenised<SavedFilterRecord>| {
                r.open(p.key, "saved_filters", |rec, batch, owner| {
                    batch.text(owner("name"), &mut rec.name);
                    batch.text(owner("description"), &mut rec.description);
                    batch.text(owner("oql"), &mut rec.oql);
                })
            })
            .await
        }
        Entity::FilterStars => {
            let sql = format!(
                "SELECT user_id, filter_id, starred_at FROM saved_filter_stars
                  WHERE filter_id IN (SELECT id FROM saved_filters WHERE {}) ORDER BY filter_id, user_id",
                filters_where(instance)
            );
            rows(read, sql, ids, out, |r: FilterStarRecord| r).await
        }
    }
}

/// One personal space of a full-instance archive: the records of its owner's
/// archive, sealed (see [`sealed`]).
async fn sealed_space(
    read: &mut PgConnection,
    out: &mut Out<'_>,
    p: &Plan<'_>,
    space: Uuid,
    owner: Option<Uuid>,
) -> ApiResult<()> {
    // Those who can read it, as they are in the archive.
    let readers: Vec<UserRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users
          WHERE id = $2 OR id IN (SELECT user_id FROM project_members WHERE project_id = $1)"
    )))
    .bind(space)
    .bind(owner)
    .fetch_all(&mut *read)
    .await?;
    let mut people = BTreeMap::new();
    for r in readers {
        let id = r.id;
        let sign_on = r.clone().sign_on_digest(p.key)?;
        let record = sealed::person_digest(&r.into_record(p.req, p.key)?);
        people.insert(id, sealed::Person { record, sign_on });
    }
    let own = ExportJob {
        scope: ScopeKind::Space,
        project_ids: Vec::new(),
        space_id: Some(space),
        include_emails: false,
        include_password_hashes: false,
    };
    let plan = Plan {
        req: &own,
        key: p.key,
        projects: vec![space],
        contained: Contained::of(read, &[space]).await?,
        users: Vec::new(),
        spaces: Vec::new(),
        agile: AgileData::default(),
    };
    out.sealer = Some(Sealer::new(p.key, space, owner, &people));
    for e in Entity::ALL.iter().filter(|e| e.in_a_space()) {
        if let Some(sealer) = &mut out.sealer {
            sealer.file(*e);
        }
        Box::pin(entity(read, out, *e, &plan)).await?;
    }
    let Some(sealer) = out.sealer.take() else {
        unreachable!("set above")
    };
    out.in_spaces += sealer.remembered;
    let last = sealer.finish();
    out.flush(vec![last]).await
}

/// Saved filters in scope: all of them, or those shared with the projects.
fn filters_where(instance: bool) -> &'static str {
    if instance {
        "$1::uuid[] IS NOT NULL"
    } else {
        "visibility = 'project' AND project_id = ANY($1)"
    }
}

/// Encode already-loaded records in batches.
async fn cached<T: Clone + Serialize + Send + 'static>(
    out: &mut Out<'_>,
    items: &[T],
) -> ApiResult<()> {
    for batch in items.chunks(BATCH) {
        out.flush(batch.to_vec()).await?;
    }
    Ok(())
}

pub fn filename(scope: &Scope, at: DateTime<Utc>) -> String {
    let name = match scope.project_keys.as_slice() {
        [] => scope.kind.as_str().to_owned(),
        [one] => one.to_lowercase(),
        [first, rest @ ..] => format!("{}-and-{}-more", first.to_lowercase(), rest.len()),
    };
    format!("oxidocket-{name}-{}.tar.zst", at.format("%Y%m%dT%H%M%SZ"))
}

pub fn download_url(id: Uuid) -> String {
    format!("/api/v1/exports/{id}/download")
}

/// Whether this server would refuse to take the archive back, and what to
/// change then. (Its size is no reason: see `Limits::max_upload_bytes`.)
fn import_warnings(
    limits: &Limits,
    files: &BTreeMap<String, FileEntry>,
    in_spaces: u64,
    too_compact: bool,
) -> Vec<Value> {
    let bytes: u64 = files.values().map(|f| f.bytes).sum();
    let records: u64 = Entity::ALL
        .iter()
        .filter(|e| e.is_remembered())
        .filter_map(|e| files.get(e.file()))
        .map(|f| f.records)
        .sum::<u64>()
        + in_spaces;
    // The headers of the members and the manifest take a little, too.
    let mut changes = Vec::new();
    if bytes + (1 << 21) > limits.max_uncompressed_bytes {
        let needed = bytes + (1 << 21);
        changes.push(format!(
            "OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES to at least {needed}"
        ));
    }
    if records > limits.max_records {
        // Not the exact number, which would tell how much the spaces hold.
        let records = records.next_multiple_of(1_000_000);
        changes.push(format!(
            "OXIDOCKET_IMPORT_MAX_RECORDS to at least {records}"
        ));
    }
    if too_compact {
        let more = limits.max_ratio.saturating_mul(10);
        changes.push(format!(
            "OXIDOCKET_IMPORT_MAX_RATIO to a higher value, such as {more}"
        ));
    }
    if changes.is_empty() {
        return Vec::new();
    }
    vec![json!({
        "code": "import_limits",
        "message": format!(
            "This server's limits would refuse this archive. Before you import it, set {}.",
            changes.join(" and ")
        ),
    })]
}

/// Export into the chunk table under `archive_id`. Returns the job result.
#[allow(clippy::too_many_lines)] // the two passes read best together
pub async fn run(
    state: &AppState,
    archive_id: Uuid,
    requester: Uuid,
    req: &ExportJob,
    beat: &Heartbeat,
) -> ApiResult<Value> {
    // Both connections now (see job_connection_pair); the writer starts in pass 2.
    let (mut read_conn, mut write_conn) = super::job_connection_pair(&state.portability_db).await?;
    let mut read = sqlx::Connection::begin(&mut *read_conn).await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *read)
        .await?;
    let instance = req.scope == ScopeKind::Instance;
    let projects: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, key FROM projects
          WHERE kind = 'team' AND ($1 OR id = ANY($2)) ORDER BY key COLLATE \"C\"",
    )
    .bind(instance)
    .bind(&req.project_ids)
    .fetch_all(&mut *read)
    .await?;
    if !instance && projects.len() != req.project_ids.len() {
        return Err(ApiError::not_found("project"));
    }
    // All of them, or the one that its owner asked for, if it still is theirs.
    let spaces: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, owner_id FROM projects
          WHERE kind = 'personal' AND ($1 OR (id = $2 AND owner_id = $3)) ORDER BY id",
    )
    .bind(instance)
    .bind(req.space_id)
    .bind(requester)
    .fetch_all(&mut *read)
    .await?;
    let own_space = req.scope == ScopeKind::Space;
    if own_space && spaces.is_empty() {
        return Err(ApiError::not_found("personal project"));
    }
    let project_ids: Vec<Uuid> = if own_space {
        spaces.iter().map(|s| s.0).collect()
    } else {
        projects.iter().map(|p| p.0).collect()
    };
    let contained = Contained::of(&mut read, &project_ids).await?;
    let users: Vec<Uuid> = if instance {
        sqlx::query_scalar("SELECT coalesce(array_agg(id), '{}') FROM users")
            .fetch_one(&mut *read)
            .await?
    } else {
        sqlx::query_scalar(REFERENCED_USERS)
            .persistent(false)
            .bind(&project_ids)
            .bind(&contained.issues)
            .bind(&contained.pages)
            .bind(&contained.files)
            .fetch_one(&mut *read)
            .await?
    };
    let dropped_links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM issue_links WHERE (source_id = ANY($1)) <> (target_id = ANY($1))",
    )
    .persistent(false)
    .bind(&contained.issues)
    .fetch_one(&mut *read)
    .await?;
    let mut agile = AgileData::default();
    for id in &project_ids {
        let one = agile_import::export_project(&mut read, &state.config.secret_key, *id).await?;
        agile.boards.extend(one.boards);
        agile.columns.extend(one.columns);
        agile.board_ranks.extend(one.board_ranks);
        agile.sprints.extend(one.sprints);
        agile.sprint_issues.extend(one.sprint_issues);
    }
    let plan = Plan {
        req,
        key: &state.config.secret_key,
        projects: project_ids.clone(),
        contained,
        users,
        spaces,
        agile,
    };
    #[allow(clippy::cast_precision_loss)] // progress only
    let step = |i: usize| (i + 1) as f32 / Entity::ALL.len() as f32;

    // Pass 1: measure every file.
    let mut entries = BTreeMap::new();
    let mut counts = BTreeMap::new();
    for (i, e) in Entity::ALL
        .iter()
        .filter(|e| instance || !e.instance_only_file())
        .enumerate()
    {
        let mut out = Out {
            key: &state.config.secret_key,
            write: None,
            archive_id,
            seq: 0,
            sealer: None,
            in_spaces: 0,
            sink: Some(Sink::Measure(MemberStats::default())),
        };
        entity(&mut read, &mut out, *e, &plan).await?;
        let Some(Sink::Measure(measured)) = out.sink else {
            unreachable!("pass 1 measures")
        };
        let entry = measured.finish();
        counts.insert(e.count_key().to_owned(), entry.records);
        entries.insert(e.file().to_owned(), entry);
        beat.set(0.05 + 0.45 * step(i));
    }
    let scope = Scope {
        kind: req.scope,
        project_keys: if instance {
            Vec::new()
        } else {
            projects.iter().map(|p| p.1.clone()).collect()
        },
    };
    let includes = Includes {
        emails: req.include_emails,
        password_hashes: req.include_password_hashes && instance,
    };
    let created_at = Utc::now();
    let mut manifest = codec::manifest(
        scope.clone(),
        includes,
        created_at,
        counts.clone(),
        entries.clone(),
    );
    manifest.spaces_key = instance.then(|| sealed::key_id(&state.config.secret_key));

    // Pass 2: write the archive.
    let mut write = sqlx::Connection::begin(&mut *write_conn).await?;
    store::create(
        &mut write,
        NewArchive {
            id: archive_id,
            kind: "export",
            scope: req.scope,
            source: "oxidocket",
            project_ids: if instance { Vec::new() } else { project_ids },
            created_by: requester,
            filename: filename(&scope, created_at),
        },
    )
    .await?;
    let limit = export_limit();
    let mut packer = blocking(move || {
        let mut p = Packer::new(limit).map_err(io_err)?;
        p.member(MANIFEST, &codec::manifest_bytes(&manifest).map_err(io_err)?)
            .map_err(io_err)?;
        Ok(Box::new(p))
    })
    .await?;
    let mut seq = 0;
    let mut in_spaces = 0;
    for (i, e) in Entity::ALL
        .iter()
        .filter(|e| instance || !e.instance_only_file())
        .enumerate()
    {
        packer
            .begin(e.file(), entries[e.file()].clone())
            .map_err(io_err)?;
        let mut out = Out {
            key: &state.config.secret_key,
            write: Some(&mut write),
            archive_id,
            seq,
            sealer: None,
            in_spaces: 0,
            sink: Some(Sink::Pack(packer)),
        };
        entity(&mut read, &mut out, *e, &plan).await?;
        seq = out.seq;
        in_spaces += out.in_spaces;
        let Some(Sink::Pack(returned)) = out.sink else {
            unreachable!("pass 2 packs")
        };
        packer = returned;
        packer.end().map_err(io_err)?;
        beat.set(0.5 + 0.45 * step(i));
    }
    read.commit().await?;
    super::close_job_connection(read_conn).await;
    let too_compact = packer.too_compact();
    let (chunks, sha256, size) = blocking(move || packer.finish().map_err(io_err)).await?;
    let mut out = Out {
        key: &state.config.secret_key,
        write: Some(&mut write),
        archive_id,
        seq,
        sealer: None,
        in_spaces: 0,
        sink: None,
    };
    out.store(chunks).await?;
    let stored = store::complete(&mut write, archive_id, size, &sha256).await?;
    write.commit().await?;
    super::close_job_connection(write_conn).await;

    let mut warnings = Vec::new();
    if dropped_links > 0 {
        warnings.push(json!({
            "code": "links_dropped",
            "message": format!("{dropped_links} links to issues in projects outside the export were left out"),
            "count": dropped_links,
        }));
    }
    warnings.extend(import_warnings(
        &super::LIMITS,
        &entries,
        in_spaces,
        too_compact,
    ));
    // Administrators can read the results of jobs.
    let counts = (!own_space).then_some(counts);
    Ok(json!({
        "archive_id": stored.id,
        "filename": stored.filename,
        "bytes": stored.size_bytes,
        "sha256": stored.sha256,
        "expires_at": stored.expires_at,
        "download_url": download_url(stored.id),
        "counts": counts,
        "warnings": warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_which_limits_an_import_needs() {
        let limits = Limits::default();
        let files = |bytes, records| {
            let entry = FileEntry {
                bytes,
                records,
                sha256: String::new(),
            };
            BTreeMap::from([(Entity::Issues.file().to_owned(), entry)])
        };
        let said = |files, in_spaces, compact| {
            import_warnings(&limits, &files, in_spaces, compact)
                .first()
                .map(|w| w["message"].as_str().unwrap_or_default().to_owned())
        };
        assert_eq!(said(files(1000, 10), 10, false), None);
        // What the personal spaces hold counts, but the number does not tell it.
        let most = limits.max_records;
        let text = said(files(1000, most - 5), 6, false).unwrap();
        assert!(
            text.contains("OXIDOCKET_IMPORT_MAX_RECORDS to at least 21000000"),
            "{text}"
        );
        let text = said(files(64 << 30, 1), 0, true).unwrap();
        assert!(
            text.contains("MAX_UNCOMPRESSED_BYTES") && text.contains("MAX_RATIO"),
            "{text}"
        );
    }
}
