// SPDX-License-Identifier: MPL-2.0

//! Finding users by reference: the one resolver behind the MCP `find_users`
//! tool and the assignee (and other user) fields an agent fills in with a
//! name instead of an id.
//!
//! A *reference* is a user id, a username, a display name, an email address,
//! or a fragment of a username, display name or email address. It resolves
//! only if it names **exactly one active user**; otherwise the error lists up
//! to [`MAX_CANDIDATES`] candidates (username and display name only, never an
//! address) so the caller can retry precisely.
//!
//! Who may use what:
//! * Without the *search* right, only an id or a username resolves (what the
//!   REST API accepts too). That keeps a key that may only edit issues from
//!   being a user directory.
//! * With it, exact display names, fragments of usernames and display names
//!   and an exact full email address (through the blind index) resolve.
//! * Fragments of an **email address** (decrypt-and-filter, see
//!   [`super::directory`]) are for administrators only, the same ceiling as
//!   `GET /users`: a match on a fragment is itself information, so for
//!   anyone else it would be an oracle for other people's addresses.
//!
//! Results carry an email address only where [`User::visible_to`] allows it
//! (the user themself and administrators).

use std::collections::HashMap;

use sqlx::PgPool;
use uuid::Uuid;

use super::{User, UserRow, directory::UserDirectory, email, name};
use crate::{
    auth::AuthUser,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    user_columns,
};

/// Shortest query (after trimming) that is searched for.
pub const MIN_QUERY: usize = 2;
pub const MAX_QUERY: usize = 200;
/// Most users a search returns.
pub const MAX_MATCHES: usize = 25;
/// Most candidates an ambiguous reference lists.
pub const MAX_CANDIDATES: usize = 10;

/// What a search needs: the database, the per-pod directory of decrypted
/// names and addresses, and the instance key (for the blind indexes and
/// decrypting).
#[derive(Clone, Copy)]
pub struct Directory<'a> {
    pub db: &'a PgPool,
    pub directory: &'a UserDirectory,
    pub key: &'a SecretKey,
}

/// A search result: at most [`MAX_MATCHES`] active users, best match first.
#[derive(Debug)]
pub struct Found {
    pub users: Vec<User>,
    /// More users matched than are listed.
    pub more: bool,
}

/// How exactly a user matched. Lower is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Tier {
    /// The id, the username or the full email address.
    Identifier = 0,
    /// The whole display name.
    DisplayName = 1,
    /// A fragment.
    Fragment = 2,
}

struct Hit {
    user: UserRow,
    names: name::Names,
    tier: Tier,
}

#[derive(sqlx::FromRow)]
struct HitRow {
    #[sqlx(flatten)]
    user: UserRow,
}

/// Trim and validate a reference or query.
fn clean(raw: &str, field: &str) -> ApiResult<String> {
    let q = raw.trim();
    if super::has_nul(q) {
        return Err(ApiError::invalid(field, "must not contain NUL characters"));
    }
    let len = q.chars().count();
    if len < MIN_QUERY {
        return Err(ApiError::invalid(
            field,
            format!("must be at least {MIN_QUERY} characters"),
        ));
    }
    if len > MAX_QUERY {
        return Err(ApiError::invalid(
            field,
            format!("must be at most {MAX_QUERY} characters"),
        ));
    }
    Ok(q.to_owned())
}

/// `username (Display Name)`, the only thing a candidate list reveals.
fn describe(n: &name::Names) -> String {
    format!("{} ({})", n.username, n.display_name)
}

impl Directory<'_> {
    /// Active users matching `q`, best first, at most `limit`.
    async fn hits(
        &self,
        viewer: &AuthUser,
        q: &str,
        search: bool,
        limit: usize,
    ) -> ApiResult<Vec<Hit>> {
        let id = Uuid::try_parse(q).ok();
        // Identifiers, whoever asks: an id, a username (blind index), and
        // with the search right a full address (blind index).
        let by_address = (search && q.contains('@') && !q.contains(char::is_whitespace))
            .then(|| email::blind_index(self.key, q));
        let identifiers: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users
          WHERE id = $1 OR username_bidx = $2 OR email_bidx = $3",
        )
        .bind(id)
        .bind(name::username_index(self.key, q).as_slice())
        .bind(by_address.as_ref().map(<[u8; 32]>::as_slice))
        .fetch_all(self.db)
        .await?;
        let mut tiers: HashMap<Uuid, Tier> = identifiers
            .into_iter()
            .map(|u| (u, Tier::Identifier))
            .collect();
        if search {
            // Names and addresses are encrypted: they are matched in the
            // per-pod directory (see `users::directory`), which also
            // orders by `(tier, lower(username), id)`. Only administrators
            // may match fragments of addresses.
            let snapshot = self.directory.snapshot(self.db, self.key).await?;
            for u in snapshot.ids_with_display_name(q) {
                tiers.entry(u).or_insert(Tier::DisplayName);
            }
            let mut fragments = snapshot.ids_matching_names(q);
            if viewer.is_admin {
                fragments.extend(snapshot.ids_matching_email(q));
            }
            for u in fragments {
                tiers.entry(u).or_insert(Tier::Fragment);
            }
            let mut ordered: Vec<(Tier, usize, Uuid)> = tiers
                .iter()
                .map(|(u, t)| (*t, snapshot.position(*u).unwrap_or(usize::MAX), *u))
                .collect();
            ordered.sort_unstable();
            return self
                .fetch(ordered.into_iter().map(|(t, _, u)| (u, t)).collect(), limit)
                .await;
        }
        let mut ordered: Vec<(Uuid, Tier)> = tiers.into_iter().collect();
        ordered.sort_unstable_by_key(|(u, _)| *u);
        self.fetch(ordered, limit).await
    }

    /// The active users among `ordered` (id, tier), in that order, at most `limit`.
    async fn fetch(&self, ordered: Vec<(Uuid, Tier)>, limit: usize) -> ApiResult<Vec<Hit>> {
        let ids: Vec<Uuid> = ordered.iter().map(|(u, _)| *u).collect();
        let tier_of: HashMap<Uuid, Tier> = ordered.into_iter().collect();
        let rows: Vec<HitRow> = sqlx::query_as(concat!(
            "SELECT ",
            user_columns!(),
            " FROM users JOIN unnest($1::uuid[]) WITH ORDINALITY AS o(oid, ord) ON o.oid = users.id
         WHERE is_active ORDER BY o.ord LIMIT $2"
        ))
        .bind(&ids)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(self.db)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let tier = tier_of.get(&r.user.id()).copied().unwrap_or(Tier::Fragment);
                Hit {
                    names: r.user.names(self.key),
                    user: r.user,
                    tier,
                }
            })
            .collect())
    }

    /// Search users (`users.find`). `search` says whether the caller may
    /// search at all; without it only the exact id or username matches, and
    /// asking for more is refused.
    pub async fn find(&self, viewer: &AuthUser, query: &str, search: bool) -> ApiResult<Found> {
        if !search {
            return Err(ApiError::forbidden(
                "searching for users requires the users.find grant",
            ));
        }
        let q = clean(query, "query")?;
        let mut hits = self.hits(viewer, &q, true, MAX_MATCHES + 1).await?;
        let more = hits.len() > MAX_MATCHES;
        hits.truncate(MAX_MATCHES);
        Ok(Found {
            users: hits
                .into_iter()
                .map(|h| h.user.visible_to(viewer, self.key))
                .collect(),
            more,
        })
    }

    /// The one active user `reference` names, or a 422 on `field` saying why
    /// not (nobody, or who it could be).
    pub async fn resolve(
        &self,
        viewer: &AuthUser,
        reference: &str,
        search: bool,
        field: &str,
    ) -> ApiResult<Uuid> {
        let q = clean(reference, field)?;
        let hits = self.hits(viewer, &q, search, MAX_MATCHES + 1).await?;
        // The best tier that has exactly one user wins: an exact username
        // beats the people whose names merely contain it.
        let at = |tier: Tier| hits.iter().filter(move |h| h.tier == tier);
        if let (Some(only), None) = (at(Tier::Identifier).next(), at(Tier::Identifier).nth(1)) {
            return Ok(only.user.id());
        }
        // Two users matching as identifiers (say a username that looks like
        // another user's id) is ambiguous: never fall through to a weaker match.
        if at(Tier::Identifier).nth(1).is_some() {
            return Err(Self::ambiguous(
                field,
                &q,
                &at(Tier::Identifier).collect::<Vec<_>>(),
            ));
        }
        if let (Some(only), None) = (at(Tier::DisplayName).next(), at(Tier::DisplayName).nth(1)) {
            return Ok(only.user.id());
        }
        match hits.as_slice() {
            [] if search => Err(ApiError::invalid(
                field,
                format!("no active user matches {q:?}"),
            )),
            [] => Err(ApiError::invalid(
                field,
                format!(
                    "no active user has the id or username {q:?} (this key can only name users by id or username)"
                ),
            )),
            [only] => Ok(only.user.id()),
            many => Err(Self::ambiguous(field, &q, &many.iter().collect::<Vec<_>>())),
        }
    }

    /// The error for a reference that names several users: up to
    /// [`MAX_CANDIDATES`] of them, as username and display name only.
    fn ambiguous(field: &str, q: &str, many: &[&Hit]) -> ApiError {
        let listed: Vec<String> = many
            .iter()
            .take(MAX_CANDIDATES)
            .map(|h| describe(&h.names))
            .collect();
        let more = if many.len() > MAX_CANDIDATES {
            ", and more"
        } else {
            ""
        };
        ApiError::invalid(
            field,
            format!(
                "{q:?} matches several users: {}{more}. Repeat it with the exact username.",
                listed.join(", ")
            ),
        )
    }
}
