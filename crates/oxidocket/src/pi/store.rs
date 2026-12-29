// SPDX-License-Identifier: MPL-2.0

//! Tokenising and interpolating: the database side of `crate::pi`.

use std::{borrow::Cow, collections::HashMap, fmt::Display};

use serde_json::Value as Json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    detect::{self, find_all},
    reference::{self, Piece},
};
use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// Shown where a value no longer exists (erased) or does not belong to the
/// text that points at it.
pub const REMOVED: &str = "[removed]";
/// What stands for a value in [`hide`], as in `redact`.
const HIDDEN: &str = "[email]";

/// The most addresses one owner column may hold, counting every occurrence:
/// above it a write is refused with 422 (a text can be 100,000 characters;
/// this bounds the rows, the time of one write and the size of the stored
/// text, since each reference is 102 bytes).
pub const MAX_VALUES: usize = 500;

/// The row and column whose text holds references. Each owner owns the
/// `pi_values` rows its text points at; deleting the row deletes them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner {
    pub table: &'static str,
    /// The row's primary key as text (a UUID, or a number for history rows).
    pub id: String,
    pub column: &'static str,
}

impl Owner {
    pub fn new(table: &'static str, id: impl Display, column: &'static str) -> Self {
        Self {
            table,
            id: id.to_string(),
            column,
        }
    }

    /// Another column of the same row.
    #[must_use]
    pub fn column(&self, column: &'static str) -> Self {
        Self {
            column,
            ..self.clone()
        }
    }
}

/// The project a value belongs to, for access checks and erasure reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Not in a project (an API token's name).
    None,
    Project(Uuid),
    /// The project of this issue (looked up when the rows are inserted: a
    /// comment or history row knows its issue, not its project).
    Issue(Uuid),
}

impl Scope {
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::None => (None, None),
            Self::Project(p) => (Some(p), None),
            Self::Issue(i) => (None, Some(i)),
        }
    }
}

/// How an owner's existing values are treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The owner is new: it has no values yet (no lookup, no lock).
    New,
    /// The owner exists: values the new text no longer uses are deleted and
    /// ones it keeps are reused, under a lock that serialises concurrent
    /// writes of the same text.
    Replace,
}

/// What the ciphertext of a value is bound to: its own id and kind and the
/// owner, so a ciphertext copied onto another row (or a row pointed at another
/// owner) does not open.
fn aad(id: Uuid, kind: &str, table: &str, owner_id: &str, column: &str) -> Vec<u8> {
    format!("pi_values.value:{id}:{kind}:{table}:{owner_id}:{column}").into_bytes()
}

// ---------------------------------------------------------------- preparing

/// One value found in a text (spelling as typed).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Value {
    kind: &'static str,
    spelling: String,
}

enum Seg {
    Text(String),
    Value(usize),
}

/// A text split into escaped literal text and values (indexes into the
/// distinct values of the owner column).
struct Prepared(Vec<Seg>);

/// Escape incoming text and find the values in it, adding each new spelling
/// to `values`.
fn prepare(text: &str, values: &mut Vec<Value>) -> Prepared {
    let mut segs = Vec::new();
    let mut at = 0;
    for f in find_all(text) {
        if f.range.start > at {
            segs.push(Seg::Text(
                reference::escape(&text[at..f.range.start]).into_owned(),
            ));
        }
        let spelling = &text[f.range.clone()];
        let index = values
            .iter()
            .position(|v| v.kind == f.kind && v.spelling == spelling)
            .unwrap_or_else(|| {
                values.push(Value {
                    kind: f.kind,
                    spelling: spelling.to_owned(),
                });
                values.len() - 1
            });
        segs.push(Seg::Value(index));
        at = f.range.end;
    }
    if at < text.len() || segs.is_empty() {
        segs.push(Seg::Text(reference::escape(&text[at..]).into_owned()));
    }
    Prepared(segs)
}

impl Prepared {
    /// How many references the text will hold (a value written twice counts twice).
    fn occurrences(&self) -> usize {
        self.0.iter().filter(|s| matches!(s, Seg::Value(_))).count()
    }

    fn render(&self, ids: &[Uuid]) -> String {
        self.0
            .iter()
            .map(|s| match s {
                Seg::Text(t) => Cow::Borrowed(t.as_str()),
                Seg::Value(i) => Cow::Owned(reference::encode(ids[*i])),
            })
            .collect()
    }
}

fn too_many(field: &str) -> ApiError {
    ApiError::invalid(
        field,
        format!("contains more than {MAX_VALUES} email addresses; split the text up"),
    )
}

/// A row to insert.
struct NewRow {
    id: Uuid,
    kind: &'static str,
    owner: Owner,
    ct: Vec<u8>,
    bidx: Vec<u8>,
    /// The indexes of the other values it is also known by.
    aliases: Vec<[u8; 32]>,
    scope: Scope,
}

fn new_row(key: &SecretKey, owner: &Owner, scope: Scope, v: &Value) -> NewRow {
    let id = Uuid::now_v7();
    NewRow {
        id,
        kind: v.kind,
        ct: key.seal(
            &aad(id, v.kind, owner.table, &owner.id, owner.column),
            v.spelling.as_bytes(),
        ),
        bidx: detect::blind_index(key, v.kind, &v.spelling)
            .map(|b| b.to_vec())
            .unwrap_or_default(),
        aliases: detect::alias_indexes(key, v.kind, &v.spelling),
        owner: owner.clone(),
        scope,
    }
}

async fn insert_rows(conn: &mut PgConnection, rows: Vec<NewRow>) -> ApiResult<()> {
    for chunk in rows.chunks(5_000) {
        sqlx::query(
            "INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct,
                                    value_bidx, project_id)
             SELECT u.id, u.kind, u.owner_table, u.owner_id, u.owner_column, u.value_ct, u.value_bidx,
                    COALESCE(u.project_id, (SELECT i.project_id FROM issues i WHERE i.id = u.issue_id))
               FROM unnest($1::uuid[], $2::text[], $3::text[], $4::text[], $5::text[],
                           $6::bytea[], $7::bytea[], $8::uuid[], $9::uuid[])
                    AS u(id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx,
                         project_id, issue_id)",
        )
        .bind(chunk.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.kind).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.owner.table).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.owner.id.as_str()).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.owner.column).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.ct.as_slice()).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.bidx.as_slice()).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.scope.ids().0).collect::<Vec<_>>())
        .bind(chunk.iter().map(|r| r.scope.ids().1).collect::<Vec<_>>())
        .execute(&mut *conn)
        .await?;
        let aliases: Vec<(Uuid, &[u8])> = chunk
            .iter()
            .flat_map(|r| r.aliases.iter().map(|a| (r.id, a.as_slice())))
            .collect();
        if !aliases.is_empty() {
            sqlx::query(
                "INSERT INTO pi_value_aliases (value_id, alias_bidx)
                 SELECT * FROM unnest($1::uuid[], $2::bytea[]) ON CONFLICT DO NOTHING",
            )
            .bind(aliases.iter().map(|a| a.0).collect::<Vec<_>>())
            .bind(aliases.iter().map(|a| a.1).collect::<Vec<_>>())
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

// --------------------------------------------------------------- tokenising

/// Replace the values in `texts` (all belonging to `owner`) by references,
/// in place. Incoming text may contain anything, including reference-like
/// characters: it is escaped, never trusted. `scope` ties the values to a
/// project, for access checks and erasure.
///
/// Errors with 422 on `owner.column` when the owner would hold more than
/// [`MAX_VALUES`] values.
pub async fn tokenise_in_place(
    conn: &mut PgConnection,
    key: &SecretKey,
    owner: &Owner,
    scope: Scope,
    mode: Mode,
    texts: &mut [&mut String],
) -> ApiResult<()> {
    let mut values = Vec::new();
    let prepared: Vec<Prepared> = texts.iter().map(|t| prepare(t, &mut values)).collect();
    if prepared.iter().map(Prepared::occurrences).sum::<usize>() > MAX_VALUES {
        return Err(too_many(owner.column));
    }
    let ids = match (mode, values.is_empty()) {
        (Mode::New, true) => Vec::new(),
        _ => settle(conn, key, owner, scope, mode, &values).await?,
    };
    let rendered: Vec<String> = prepared.iter().map(|p| p.render(&ids)).collect();
    for (t, r) in texts.iter_mut().zip(rendered) {
        **t = r;
    }
    Ok(())
}

/// The ids of rows holding `values` for `owner`: existing rows are reused
/// (same kind and spelling), the rest are created, and, when replacing,
/// rows no longer used are deleted.
async fn settle(
    conn: &mut PgConnection,
    key: &SecretKey,
    owner: &Owner,
    scope: Scope,
    mode: Mode,
    values: &[Value],
) -> ApiResult<Vec<Uuid>> {
    let mut known: HashMap<(String, String), Uuid> = HashMap::new();
    if mode == Mode::Replace {
        // Concurrent writes of one owner column take turns: each reads what
        // the previous one committed, so none leaves rows nothing points at.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("pi:{}:{}:{}", owner.table, owner.id, owner.column))
            .execute(&mut *conn)
            .await?;
        // The owner's values for these addresses (found by blind index; the
        // spelling decides whether one is reused, so each is opened).
        let indexes: Vec<Vec<u8>> = values
            .iter()
            .filter_map(|v| detect::blind_index(key, v.kind, &v.spelling))
            .map(|b| b.to_vec())
            .collect();
        let rows: Vec<(Uuid, String, Vec<u8>)> = sqlx::query_as(
            "SELECT id, kind, value_ct FROM pi_values
              WHERE owner_table = $1 AND owner_id = $2 AND owner_column = $3
                AND value_bidx = ANY($4)",
        )
        .bind(owner.table)
        .bind(&owner.id)
        .bind(owner.column)
        .bind(&indexes)
        .fetch_all(&mut *conn)
        .await?;
        for (id, kind, ct) in rows {
            let plain = key.open(&aad(id, &kind, owner.table, &owner.id, owner.column), &ct);
            if let Some(spelling) = plain.ok().and_then(|p| String::from_utf8(p).ok()) {
                known.insert((kind, spelling), id);
            }
        }
    }
    let mut ids = Vec::with_capacity(values.len());
    let mut fresh = Vec::new();
    for v in values {
        if let Some(id) = known.get(&(v.kind.to_owned(), v.spelling.clone())) {
            ids.push(*id);
        } else {
            let row = new_row(key, owner, scope, v);
            ids.push(row.id);
            fresh.push(row);
        }
    }
    insert_rows(conn, fresh).await?;
    if mode == Mode::Replace {
        sqlx::query(
            "DELETE FROM pi_values
              WHERE owner_table = $1 AND owner_id = $2 AND owner_column = $3
                AND NOT (id = ANY($4))",
        )
        .bind(owner.table)
        .bind(&owner.id)
        .bind(owner.column)
        .bind(&ids)
        .execute(&mut *conn)
        .await?;
    }
    Ok(ids)
}

/// One text of one owner column, for [`tokenise_new_batch`].
pub struct Slot<'a> {
    pub owner: Owner,
    pub scope: Scope,
    pub text: &'a mut String,
}

/// [`tokenise_in_place`] for many new owners at once (an import): one insert
/// for all their values. Each slot is its own owner column.
pub async fn tokenise_new_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    slots: &mut [Slot<'_>],
) -> ApiResult<()> {
    let mut rows = Vec::new();
    let mut rendered = Vec::with_capacity(slots.len());
    for slot in slots.iter() {
        let mut values = Vec::new();
        let prepared = prepare(slot.text, &mut values);
        if prepared.occurrences() > MAX_VALUES {
            return Err(too_many(slot.owner.column));
        }
        let ids: Vec<Uuid> = values
            .iter()
            .map(|v| {
                let row = new_row(key, &slot.owner, slot.scope, v);
                let id = row.id;
                rows.push(row);
                id
            })
            .collect();
        rendered.push(prepared.render(&ids));
    }
    insert_rows(conn, rows).await?;
    for (slot, text) in slots.iter_mut().zip(rendered) {
        *slot.text = text;
    }
    Ok(())
}

/// [`tokenise_new_batch`] for JSON documents (imported history values): every
/// string anywhere in each document belongs to the document's owner.
pub async fn tokenise_json_new_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    docs: &mut [(Owner, Scope, &mut Json)],
) -> ApiResult<()> {
    let mut slots = Vec::new();
    for (owner, scope, doc) in docs.iter_mut() {
        let mut leaves = Vec::new();
        string_leaves(doc, &mut leaves);
        slots.extend(leaves.into_iter().map(|text| Slot {
            owner: owner.clone(),
            scope: *scope,
            text,
        }));
    }
    tokenise_new_batch(conn, key, &mut slots).await
}

/// One text, tokenised (see [`tokenise_in_place`]).
pub async fn tokenise(
    conn: &mut PgConnection,
    key: &SecretKey,
    owner: &Owner,
    scope: Scope,
    mode: Mode,
    text: &str,
) -> ApiResult<String> {
    let mut text = text.to_owned();
    tokenise_in_place(conn, key, owner, scope, mode, &mut [&mut text]).await?;
    Ok(text)
}

/// A JSON document tokenised: every string anywhere in it (history values
/// hold text, and objects such as a parent's summary) belongs to `owner`.
pub async fn tokenise_json(
    conn: &mut PgConnection,
    key: &SecretKey,
    owner: &Owner,
    scope: Scope,
    mode: Mode,
    value: &Json,
) -> ApiResult<Json> {
    let mut value = value.clone();
    let mut leaves = Vec::new();
    string_leaves(&mut value, &mut leaves);
    tokenise_in_place(conn, key, owner, scope, mode, &mut leaves).await?;
    Ok(value)
}

/// A JSON document with every address in its strings replaced by `[email]`,
/// for diagnostics that nothing reads back (job results).
pub fn redact_json(value: &Json) -> Json {
    let mut value = value.clone();
    let mut leaves = Vec::new();
    string_leaves(&mut value, &mut leaves);
    for leaf in leaves {
        *leaf = detect::redact(leaf);
    }
    value
}

/// A JSON document made safe to store in a tokenised column by a writer that
/// has no owner to tokenise for (a history entry about a link or a sprint
/// name, which are never free text): addresses are replaced by `[email]`,
/// reference characters escaped.
pub fn scrub_json(value: &Json) -> Json {
    let mut value = value.clone();
    let mut leaves = Vec::new();
    string_leaves(&mut value, &mut leaves);
    for leaf in leaves {
        *leaf = reference::escape(&detect::redact(leaf)).into_owned();
    }
    value
}

/// Whether tokenising `value` would write anything (an address in it): a
/// cheap test that lets a caller skip allocating an owner id.
pub fn holds_values(value: &Json) -> bool {
    match value {
        Json::String(s) => !find_all(s).is_empty(),
        Json::Array(a) => a.iter().any(holds_values),
        Json::Object(o) => o.values().any(holds_values),
        _ => false,
    }
}

fn string_leaves<'a>(value: &'a mut Json, out: &mut Vec<&'a mut String>) {
    match value {
        Json::String(s) => out.push(s),
        Json::Array(a) => a.iter_mut().for_each(|v| string_leaves(v, out)),
        Json::Object(o) => o.values_mut().for_each(|v| string_leaves(v, out)),
        _ => {}
    }
}

// ------------------------------------------------------------ interpolating

/// A stored text as people see it who may not know the values in it. (Never
/// [`REMOVED`]: that would say that somebody erased one.)
pub fn hide(stored: &str) -> String {
    let pieces = reference::split(stored).into_iter();
    let shown = pieces.map(|p| match p {
        Piece::Text(t) => t,
        Piece::Ref(_) => HIDDEN.to_owned(),
    });
    shown.collect()
}

/// Texts waiting to be interpolated: collect every text of a response, then
/// [`resolve`](Self::resolve) them with one query.
#[derive(Default)]
pub struct Batch<'a> {
    slots: Vec<(Owner, &'a mut String)>,
}

impl<'a> Batch<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// A stored text of `owner`.
    pub fn text(&mut self, owner: Owner, text: &'a mut String) {
        if text.contains(reference::OPEN) {
            self.slots.push((owner, text));
        }
    }

    /// An optional stored text.
    pub fn opt(&mut self, owner: Owner, text: &'a mut Option<String>) {
        if let Some(t) = text {
            self.text(owner, t);
        }
    }

    /// Every string of a stored JSON document of `owner`.
    pub fn json(&mut self, owner: &Owner, value: &'a mut Json) {
        let mut leaves = Vec::new();
        string_leaves(value, &mut leaves);
        for leaf in leaves {
            self.text(owner.clone(), leaf);
        }
    }

    /// Whether nothing needs resolving.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Replace each text by the original, with one query for all of them.
    /// A reference whose row is gone (erased), is not the owner's, or does
    /// not open becomes [`REMOVED`].
    pub async fn resolve(self, conn: &mut PgConnection, key: &SecretKey) -> ApiResult<()> {
        if self.slots.is_empty() {
            return Ok(());
        }
        let wanted = self.wanted();
        let found = if wanted.is_empty() {
            Known::default()
        } else {
            Known(fetch(conn, key, &wanted).await?)
        };
        self.apply(&found);
        Ok(())
    }

    /// The ids of the rows these texts point at.
    fn wanted(&self) -> Vec<Uuid> {
        let mut wanted: Vec<Uuid> = self
            .slots
            .iter()
            .flat_map(|(_, t)| reference::split(t))
            .filter_map(|p| match p {
                Piece::Ref(id) => Some(id),
                Piece::Text(_) => None,
            })
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        wanted
    }

    /// [`resolve`](Self::resolve) from rows already read (see [`Known`]):
    /// for a reader that cannot query while it streams (an export).
    pub fn apply(self, known: &Known) {
        for (owner, text) in self.slots {
            let pieces = reference::split(text);
            *text = pieces
                .into_iter()
                .map(|p| match p {
                    Piece::Text(t) => t,
                    Piece::Ref(id) => known
                        .0
                        .get(&id)
                        .filter(|s| s.is_owned_by(&owner))
                        .map_or_else(|| REMOVED.to_owned(), |s| s.plain.clone()),
                })
                .collect::<String>();
        }
    }
}

/// Values already read and opened, by id.
#[derive(Default)]
pub struct Known(HashMap<Uuid, Stored>);

impl Known {
    /// The SQL expression (a column named `pi`) that reads the values of the
    /// row `id_expr` of `table` along with the row, for [`Known::from_json`].
    /// Both come from code, never from users; qualify `id_expr` with its table
    /// (`issues.id`): an unqualified `id` would be the value's own.
    ///
    /// `columns` are the row's tokenised text columns: the lookup runs only for a
    /// row where one of them holds a reference (most rows hold none); with none
    /// given it always runs.
    pub fn select_sql(table: &str, id_expr: &str, columns: &[&str]) -> String {
        let holds_one = columns
            .iter()
            .map(|c| {
                format!(
                    "strpos({table}.{c}::text, chr({})) > 0",
                    u32::from(reference::OPEN)
                )
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        let holds_one = if holds_one.is_empty() {
            "true".to_owned()
        } else {
            holds_one
        };
        format!(
            "CASE WHEN {holds_one} THEN COALESCE((SELECT jsonb_agg(jsonb_build_array(v.id, v.kind,
                                                          v.owner_table, v.owner_id, v.owner_column,
                                                          encode(v.value_ct, 'base64')))
                         FROM pi_values v
                        WHERE v.owner_table = '{table}' AND v.owner_id = ({id_expr})::text),
                      '[]'::jsonb)
                  ELSE '[]'::jsonb END AS pi"
        )
    }

    /// Open what [`Known::select_sql`] read. A row that does not open is left out.
    pub fn from_json(key: &SecretKey, rows: &Json) -> Self {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut out = HashMap::new();
        for row in rows.as_array().into_iter().flatten() {
            let f = |i: usize| row.get(i).and_then(Json::as_str);
            let (Some(id), Some(kind), Some(table), Some(owner_id), Some(column), Some(ct)) =
                (f(0), f(1), f(2), f(3), f(4), f(5))
            else {
                continue;
            };
            let (Ok(id), Ok(ct)) = (id.parse::<Uuid>(), STANDARD.decode(ct.replace('\n', "")))
            else {
                continue;
            };
            if let Some(plain) = open(key, id, kind, (table, owner_id, column), &ct) {
                out.insert(
                    id,
                    Stored {
                        table: table.to_owned(),
                        owner_id: owner_id.to_owned(),
                        column: column.to_owned(),
                        plain,
                    },
                );
            }
        }
        Self(out)
    }
}

/// A value as stored: its owner as written in the row, and the original text.
struct Stored {
    table: String,
    owner_id: String,
    column: String,
    plain: String,
}

impl Stored {
    fn is_owned_by(&self, owner: &Owner) -> bool {
        self.table == owner.table && self.owner_id == owner.id && self.column == owner.column
    }
}

fn open(
    key: &SecretKey,
    id: Uuid,
    kind: &str,
    owner: (&str, &str, &str),
    ct: &[u8],
) -> Option<String> {
    let (table, owner_id, column) = owner;
    let plain = key.open(&aad(id, kind, table, owner_id, column), ct).ok()?;
    String::from_utf8(plain).ok()
}

/// The values with these ids: owner (as stored) and original spelling. A row
/// that does not open (tampered, moved to another owner) is left out.
async fn fetch(
    conn: &mut PgConnection,
    key: &SecretKey,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, Stored>> {
    let rows: Vec<(Uuid, String, String, String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, kind, owner_table, owner_id, owner_column, value_ct
           FROM pi_values WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = HashMap::with_capacity(rows.len());
    for (id, kind, table, owner_id, column, ct) in rows {
        if let Some(plain) = open(key, id, &kind, (&table, &owner_id, &column), &ct) {
            out.insert(
                id,
                Stored {
                    table,
                    owner_id,
                    column,
                    plain,
                },
            );
        }
    }
    Ok(out)
}
