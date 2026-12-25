// SPDX-License-Identifier: MPL-2.0

//! Quick search of pages, for the command palette and for choosing a page to
//! link to.
//!
//! **What it costs.** Bodies can be long (200,000 characters) and nobody waits
//! for a palette, so what a search reads is bounded: titles of every page the
//! caller can see, and bodies of the last changed ones up to [`BODY_BYTES`]
//! (`ILIKE` reads about 140 MB a second, per word).
//!
//! **Why no trigram index.** On `pages.body` it is written again whenever any
//! indexed column of the row changes, such as a rank or the trash: measured
//! with 20 KB of text, 3 ms a page instead of 3 microseconds, so half a minute
//! under the project's lock for a tree of 10,000. And a restricted caller may
//! not use one (see [`guard`]), which is nearly everybody as soon as one
//! person has a private space.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    guard::{self, Scope},
    issues::bind_all,
    oql::compile::{MAX_WORDS, Param, Sql, text_match},
    prefix_pattern,
    quick::{MIN_TEXT_LEN, SUMMARY_CANDIDATES},
};
use crate::{
    crypto::SecretKey,
    error::ApiResult,
    pages::{
        cards::{self, PageCard},
        paths, store,
    },
    pi::{self, reference},
    work::issues::like_pattern,
};

/// Bodies are searched in the last changed pages, up to this many bytes of
/// text and this many pages.
pub const BODY_BYTES: i64 = 16 << 20;
pub const BODY_WINDOW: i64 = 5_000;
/// Bodies read to cut snippets from, at most.
const SNIPPET_BYTES: i64 = 2 << 20;
/// Characters of a snippet before the match, and in all.
const SNIPPET_BEFORE: usize = 60;
const SNIPPET_LEN: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageMatched {
    /// The query is the page's short id.
    Id,
    Title,
    Body,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PageHit {
    pub page: PageCard,
    pub matched: PageMatched,
    /// The text around the match in the body: Markdown on one line, cut
    /// anywhere, so show it as plain text. `null` when the title matched or
    /// the page is found by an address only.
    pub snippet: Option<String>,
    /// Higher is better; only meaningful within one response.
    pub score: f64,
}

#[derive(sqlx::FromRow)]
struct Scored {
    id: Uuid,
    score: f64,
    matched: String,
}

/// The ranked statement for `q` over the pages `scope` can see (`None`:
/// nothing can match). As for issues, candidates come in tiers: the short id;
/// titles with every word; titles or bodies with every word, among the last
/// changed pages. Pages that mention an address in `q` are looked up before
/// the last changed ones are taken, so an old page is found too.
pub fn statement(
    sql: &mut Sql,
    key: &SecretKey,
    scope: &Scope,
    q: &str,
    limit: u32,
) -> Option<String> {
    let ids = sql.bind(Param::UuidArray(scope.projects.clone()));
    sql.visible_projects = Some(ids.clone());
    let visible = format!("g.project_id = ANY({ids}) AND g.deleted_at IS NULL");
    let mut branches = Vec::new();
    if paths::is_short_id(q) {
        let id = sql.bind_text(q);
        branches.push(format!(
            "SELECT g.id, 100::float8 AS score, 'id' AS matched, g.updated_at
               FROM pages g WHERE g.short_id = {id} AND {visible}"
        ));
    }
    if q.chars().count() >= MIN_TEXT_LEN {
        let title_match = text_match(sql, &["g.title"], q)?;
        let words = q.split_whitespace().take(MAX_WORDS);
        let (addresses, words): (Vec<&str>, Vec<&str>) =
            words.partition(|w| !pi::search::indexes(key, w).is_empty());
        let columns = ["g.title", "g.body"];
        let mentions = text_match(sql, &columns, &addresses.join(" "))
            .map_or(String::new(), |m| format!("AND ({m})"));
        let anywhere =
            text_match(sql, &columns, &words.join(" ")).unwrap_or_else(|| "true".to_owned());
        let phrase = sql.bind_text(like_pattern(q));
        let prefix = sql.bind_text(prefix_pattern(q));
        let title_where = guard::visible_first(&visible, &title_match, scope.restricted);
        let (cap, window, bytes) = (
            sql.bind(Param::Int(SUMMARY_CANDIDATES)),
            sql.bind(Param::Int(BODY_WINDOW)),
            sql.bind(Param::Int(BODY_BYTES)),
        );
        // `octet_length` does not read a long text, only its header.
        branches.push(format!(
            "SELECT g.id,
                    (CASE WHEN g.title ILIKE {phrase} THEN 4 ELSE 0 END
                     + CASE WHEN g.title ILIKE {prefix} THEN 2 ELSE 0 END
                     + CASE WHEN {title_match} THEN 2 ELSE 0.5 END)::float8 AS score,
                    CASE WHEN {title_match} THEN 'title' ELSE 'body' END AS matched,
                    g.updated_at
               FROM ((SELECT g.id FROM pages g
                       WHERE {title_where}
                       ORDER BY (g.title ILIKE {prefix}) DESC, (g.title ILIKE {phrase}) DESC,
                                g.updated_at DESC
                       LIMIT {cap})
                     UNION
                     (SELECT g.id
                        FROM (SELECT w.id, sum(w.size) OVER (ORDER BY w.updated_at DESC, w.id) - w.size AS before
                                FROM (SELECT g.id, g.updated_at, octet_length(g.body)::bigint AS size
                                        FROM pages g WHERE {visible} {mentions}
                                       ORDER BY g.updated_at DESC, g.id LIMIT {window}) w) w
                        JOIN pages g ON g.id = w.id
                       WHERE CASE WHEN w.before < {bytes} THEN ({anywhere}) ELSE false END
                       ORDER BY g.updated_at DESC LIMIT {cap})) c
               JOIN pages g ON g.id = c.id"
        ));
    }
    if branches.is_empty() {
        return None;
    }
    let limit = sql.bind(Param::Int(i64::from(limit)));
    Some(format!(
        "SELECT id, max(score) AS score, (array_agg(matched ORDER BY score DESC))[1] AS matched
           FROM ({}) hits
          GROUP BY id, updated_at
          ORDER BY max(score) DESC, updated_at DESC, id
          LIMIT {limit}",
        branches.join(" UNION ALL ")
    ))
}

/// The best pages for `q`, best first.
pub async fn search(
    conn: &mut PgConnection,
    key: &SecretKey,
    user: Uuid,
    q: &str,
    limit: u32,
) -> ApiResult<Vec<PageHit>> {
    let scope = guard::page_scope(conn, user).await?;
    if scope.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = Sql::new(user).with_key(key);
    let Some(text) = statement(&mut sql, key, &scope, q, limit) else {
        return Ok(Vec::new());
    };
    let scored: Vec<Scored> = bind_all(
        sqlx::query(sqlx::AssertSqlSafe(scope.sql(&text))),
        &sql.params,
    )
    .try_map(|row| sqlx::FromRow::from_row(&row))
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = scored.iter().map(|s| s.id).collect();
    let mut cards = cards::of(conn, key, &ids).await?;
    let in_body: Vec<Uuid> = scored
        .iter()
        .filter(|s| s.matched == "body")
        .map(|s| s.id)
        .collect();
    let mut snippets = snippets(conn, key, &in_body, q).await?;
    Ok(scored
        .into_iter()
        .filter_map(|s| {
            Some(PageHit {
                page: cards.remove(&s.id)?,
                matched: match s.matched.as_str() {
                    "id" => PageMatched::Id,
                    "title" => PageMatched::Title,
                    _ => PageMatched::Body,
                },
                snippet: snippets.remove(&s.id),
                score: s.score,
            })
        })
        .collect())
}

/// The text around the first match in the body of each page, best pages
/// first until [`SNIPPET_BYTES`] are read.
async fn snippets(
    conn: &mut PgConnection,
    key: &SecretKey,
    pages: &[Uuid],
    q: &str,
) -> ApiResult<HashMap<Uuid, String>> {
    let words: Vec<String> = q
        .split_whitespace()
        .take(MAX_WORDS)
        .filter(|w| pi::search::indexes(key, w).is_empty())
        .map(str::to_lowercase)
        .collect();
    if pages.is_empty() || words.is_empty() {
        return Ok(HashMap::new());
    }
    let bodies: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT g.id, g.body
           FROM (SELECT x.id, sum(octet_length(p.body)) OVER (ORDER BY x.n) AS bytes
                   FROM unnest($1::uuid[]) WITH ORDINALITY AS x(id, n) JOIN pages p ON p.id = x.id) x
           JOIN pages g ON g.id = x.id
          WHERE x.bytes <= $2",
    )
    .bind(pages)
    .bind(SNIPPET_BYTES)
    .fetch_all(&mut *conn)
    .await?;
    let mut cut: Vec<(Uuid, String)> = bodies
        .into_iter()
        .filter_map(|(id, body)| Some((id, excerpt(&body, &words)?)))
        .collect();
    let mut batch = pi::Batch::new();
    for (id, text) in &mut cut {
        batch.text(store::owner(*id, "body"), text);
    }
    batch.resolve(conn, key).await?;
    Ok(cut.into_iter().collect())
}

/// Part of a stored `body` around the first of the lower-case `words` that is
/// in it, on one line. Never part of a reference to a personal value: it would
/// not be recognized as one.
fn excerpt(body: &str, words: &[String]) -> Option<String> {
    let at = words.iter().find_map(|w| find_ignoring_case(body, w))?;
    let start = body[..at]
        .char_indices()
        .rev()
        .nth(SNIPPET_BEFORE - 1)
        .map_or(0, |(i, _)| i);
    // Inside a reference: start after it.
    let start = match body[start..].find(|c| !reference::is_part(c)) {
        Some(n) if n > 0 && !body[start..].starts_with(reference::OPEN) => start + n,
        _ => start,
    };
    let rest = &body[start..];
    let end = rest
        .char_indices()
        .nth(SNIPPET_LEN)
        .map_or(rest.len(), |(i, _)| i);
    let mut text = &rest[..end];
    if end < rest.len()
        && let Some(open) = text.rfind(reference::OPEN)
        && !text[open..].contains(reference::CLOSE)
    {
        text = text[..open].trim_end_matches(reference::OPEN);
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!(
        "{}{line}{}",
        if start > 0 { "…" } else { "" },
        if end < rest.len() { "…" } else { "" }
    ))
}

/// Where lower-case `word` is in `text`, in any case.
fn find_ignoring_case(text: &str, word: &str) -> Option<usize> {
    let first = word.chars().next()?;
    text.char_indices().find_map(|(at, c)| {
        (c == first || c.to_lowercase().next() == Some(first)).then_some(())?;
        let mut rest = text[at..].chars().flat_map(char::to_lowercase);
        word.chars().all(|w| rest.next() == Some(w)).then_some(at)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(body: &str, word: &str) -> Option<String> {
        excerpt(body, &[word.to_owned()])
    }

    #[test]
    fn an_excerpt_is_around_the_match_on_one_line() {
        assert_eq!(
            cut("# One\n\ntwo  Three", "three").as_deref(),
            Some("# One two Three")
        );
        assert_eq!(cut("nothing", "three"), None);
        assert_eq!(cut("ÄÖÜ straße", "äö").as_deref(), Some("ÄÖÜ straße"));
        let long = format!("{}needle{}", "a ".repeat(500), " b".repeat(500));
        let text = cut(&long, "needle").unwrap();
        assert!(text.starts_with('…') && text.ends_with('…') && text.contains("needle"));
        assert!(text.chars().count() <= SNIPPET_LEN + 2, "{text}");
    }

    #[test]
    fn an_excerpt_never_cuts_a_reference() {
        let reference = reference::encode(Uuid::now_v7());
        for shift in 0..300 {
            let body = format!(
                "{0}{reference}{0}needle{0}{reference}{0}",
                "x".repeat(shift)
            );
            let text = cut(&body, "needle").unwrap();
            let rest = text.replace(&reference, "");
            assert!(!rest.contains(reference::is_part), "{shift}: {text:?}");
        }
    }
}
