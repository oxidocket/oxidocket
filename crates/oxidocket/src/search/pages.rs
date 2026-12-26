// SPDX-License-Identifier: MPL-2.0

//! Quick search of pages, for the command palette and for choosing a page to
//! link to.
//!
//! Two statements, the best matches first, so that a slow second one costs
//! only its own hits:
//! 1. the short id, and titles that hold every word of the query;
//! 2. if there is room left: pages with every word in the title or the text
//!    (see [`super::words`] for what that finds), last changed first.
//!
//! Both look at every page the caller can see. If the second takes longer than
//! a search may, the answer has the hits of the first and says that it is
//! incomplete.
//!
//! **Why there is no index of words.** It would list the pages of every
//! project, so a restricted caller could not use it (see [`guard`]), and that
//! is nearly everybody as soon as one person has a private space. Reading the
//! words of the visible pages takes about 15 ms per 1,000 pages of 20 KB of
//! prose, and twice that if nearly every word is a different one.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::{Connection as _, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    guard::{self, Scope},
    issues::bind_all,
    oql::compile::{Param, Sql, text_match},
    prefix_pattern,
    quick::{MAX_QUERY_LEN, MIN_TEXT_LEN},
    seen::seen,
    words,
};
use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pages::{
        cards::{self, PageCard},
        paths, store,
    },
    pi::{self, reference},
    portability::blocking,
    work::issues::like_pattern,
};

/// Bodies read to cut snippets from, at most; hits beyond have none.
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
    /// What a reader sees around the match in the body, on one line. It is
    /// plain text, not Markdown: show it as it is. `null` when the title matched or
    /// the page is found by an address only.
    pub snippet: Option<String>,
    /// Higher is better; only meaningful within one response.
    pub score: f64,
}

/// The pages found, best first.
#[derive(Debug, Default)]
pub struct Found {
    pub hits: Vec<PageHit>,
    /// Looking at the texts took too long: only `hits` from ids and titles.
    pub incomplete: bool,
}

#[derive(sqlx::FromRow)]
struct Scored {
    id: Uuid,
    score: f64,
}

/// The statement for the ids and titles of the pages `scope` can see
/// (`None`: nothing can match).
fn titles(sql: &mut Sql, scope: &Scope, q: &str, limit: usize) -> Option<String> {
    let visible = visible(sql, scope);
    let mut branches = Vec::new();
    if paths::is_short_id(q) {
        let id = sql.bind_text(q);
        branches.push(format!(
            "SELECT g.id, {ID_SCORE}::float8 AS score, g.updated_at
               FROM pages g WHERE g.short_id = {id} AND {visible}"
        ));
    }
    if is_text(q) {
        let matched = text_match(sql, &["g.title"], q)?;
        let phrase = sql.bind_text(like_pattern(q));
        let prefix = sql.bind_text(prefix_pattern(q));
        let matched = guard::visible_first(&visible, &matched, scope.restricted);
        branches.push(format!(
            "SELECT g.id, (CASE WHEN g.title ILIKE {phrase} THEN 4 ELSE 0 END
                           + CASE WHEN g.title ILIKE {prefix} THEN 2 ELSE 0 END + 2)::float8 AS score,
                    g.updated_at
               FROM pages g WHERE {matched}"
        ));
    }
    if branches.is_empty() {
        return None;
    }
    let limit = sql.bind(Param::Int(i64::try_from(limit).unwrap_or(i64::MAX)));
    Some(format!(
        "SELECT id, max(score) AS score FROM ({}) hits
          GROUP BY id, updated_at ORDER BY max(score) DESC, updated_at DESC, id LIMIT {limit}",
        branches.join(" UNION ALL ")
    ))
}

/// The statement for the words in titles and texts, without the pages in
/// `known`. An address in the query is looked up in the blind index.
pub fn texts(
    sql: &mut Sql,
    key: &SecretKey,
    scope: &Scope,
    q: &str,
    known: Vec<Uuid>,
    limit: usize,
) -> Option<String> {
    if !is_text(q) {
        return None;
    }
    let visible = visible(sql, scope);
    let (addresses, words) = split(key, q);
    let mentions = text_match(sql, &["g.title", "g.body"], &addresses);
    let terms = words.terms();
    let has_words = (!words.is_empty()).then(|| {
        let all = sql.bind_text(terms.join(" & "));
        let each = sql.bind(Param::TextArray(terms));
        // Looks at the page first: Postgres would otherwise read the words of
        // hidden pages too, before it joins them.
        format!(
            "CASE WHEN {visible} THEN w.words @@ {all}::tsquery OR (cardinality(w.more) > 0 AND NOT EXISTS (
                  SELECT 1 FROM unnest({each}) t
                   WHERE NOT (w.words @@ t::tsquery
                              OR EXISTS (SELECT 1 FROM unnest(w.more) m WHERE m @@ t::tsquery))))
             ELSE false END"
        )
    });
    let matched: Vec<String> = mentions
        .map(|m| format!("({m})"))
        .into_iter()
        .chain(has_words)
        .collect();
    if matched.is_empty() {
        return None;
    }
    let known = sql.bind(Param::UuidArray(known));
    let limit = sql.bind(Param::Int(i64::try_from(limit).unwrap_or(i64::MAX)));
    Some(format!(
        "SELECT g.id, {TEXT_SCORE}::float8 AS score
           FROM pages g JOIN page_words w ON w.page_id = g.id
          WHERE {visible} AND g.id <> ALL({known}) AND {}
          ORDER BY g.updated_at DESC, g.id LIMIT {limit}",
        matched.join(" AND ")
    ))
}

/// Scores of a short id, and of words that are not all in the title.
const ID_SCORE: u32 = 100;
const TEXT_SCORE: f32 = 0.5;

fn visible(sql: &mut Sql, scope: &Scope) -> String {
    let ids = sql.bind(Param::UuidArray(scope.projects.clone()));
    sql.visible_projects = Some(ids.clone());
    format!("g.project_id = ANY({ids}) AND g.deleted_at IS NULL")
}

/// Long enough to search for.
fn is_text(q: &str) -> bool {
    q.chars().count() >= MIN_TEXT_LEN || words::short_word(q)
}

/// The query as it is searched for, or a 422 on `q` that says what is wrong.
pub fn check_query(q: &str) -> ApiResult<String> {
    let q = q.trim();
    let wrong = if q.contains('\0') {
        "must not contain NUL characters"
    } else if q.chars().count() > MAX_QUERY_LEN {
        "must be at most 200 characters"
    } else if !is_text(q) {
        "must have at least 3 characters"
    } else {
        return Ok(q.to_owned());
    };
    Err(ApiError::invalid("q", wrong))
}

/// The addresses in a query, and its words.
fn split(key: &SecretKey, q: &str) -> (String, words::Query) {
    let (addresses, words): (Vec<&str>, Vec<&str>) = q
        .split_whitespace()
        .partition(|w| !pi::search::indexes(key, w).is_empty());
    (addresses.join(" "), words::Query::new(&words.join(" ")))
}

async fn run(
    conn: &mut PgConnection,
    scope: &Scope,
    sql: &Sql,
    text: &str,
) -> sqlx::Result<Vec<Scored>> {
    let text = scope.sql(text);
    bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .try_map(|row| sqlx::FromRow::from_row(&row))
        .fetch_all(conn)
        .await
}

/// The best pages of `scope` for `q`, best first. In the transaction of a
/// search, which goes on if this takes too long.
pub async fn search(
    conn: &mut PgConnection,
    key: &SecretKey,
    user: Uuid,
    scope: Scope,
    q: &str,
    limit: u32,
) -> ApiResult<Found> {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    if scope.is_empty() {
        return Ok(Found::default());
    }
    let mut incomplete = false;
    let mut scored = Vec::new();
    let mut sql = Sql::new(user).with_key(key);
    if let Some(text) = titles(&mut sql, &scope, q, limit) {
        match in_time(conn, &scope, &sql, &text).await? {
            Some(found) => scored = found,
            None => incomplete = true,
        }
    }
    let known: Vec<Uuid> = scored.iter().map(|s| s.id).collect();
    let mut sql = Sql::new(user).with_key(key);
    if !incomplete
        && known.len() < limit
        && let Some(text) = texts(&mut sql, key, &scope, q, known.clone(), limit - known.len())
    {
        match in_time(conn, &scope, &sql, &text).await? {
            Some(found) => scored.extend(found),
            None => incomplete = true,
        }
    }
    let hits = hits(conn, key, q, scored, known.len()).await?;
    Ok(Found { hits, incomplete })
}

/// `None` if it took too long.
async fn in_time(
    conn: &mut PgConnection,
    scope: &Scope,
    sql: &Sql,
    text: &str,
) -> ApiResult<Option<Vec<Scored>>> {
    // A savepoint: what was cancelled would end the transaction.
    let mut attempt = conn.begin().await?;
    match run(&mut attempt, scope, sql, text).await {
        Ok(found) => {
            attempt.commit().await?;
            Ok(Some(found))
        }
        Err(e) if guard::is_timeout(&e) => {
            attempt.rollback().await?;
            tracing::warn!("a quick search of pages took too long");
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// The pages found, the first `by_title` of them by id or title.
async fn hits(
    conn: &mut PgConnection,
    key: &SecretKey,
    q: &str,
    scored: Vec<Scored>,
    by_title: usize,
) -> ApiResult<Vec<PageHit>> {
    let ids: Vec<Uuid> = scored.iter().map(|s| s.id).collect();
    let mut cards = cards::of(conn, key, &ids).await?;
    let (_, words) = split(key, q);
    let mut snippets = snippets(conn, key, &ids[by_title..], &words).await?;
    Ok(scored
        .into_iter()
        .enumerate()
        .filter_map(|(n, s)| {
            let page = cards.remove(&s.id)?;
            let matched = if n < by_title && page.short_id == q {
                PageMatched::Id
            } else if n < by_title || (!words.is_empty() && words.matches(&page.title)) {
                PageMatched::Title
            } else {
                PageMatched::Body
            };
            Some(PageHit {
                snippet: snippets
                    .remove(&s.id)
                    .filter(|_| matched == PageMatched::Body),
                page,
                matched,
                score: s.score,
            })
        })
        .collect())
}

/// Keep the words of a page whose title and body (as stored) were just saved:
/// of the body, those that a reader sees ([`seen`]).
pub async fn keep_words(
    conn: &mut PgConnection,
    page: Uuid,
    title: &str,
    body: &str,
) -> ApiResult<()> {
    let (title, body) = (title.to_owned(), body.to_owned());
    let parts = blocking(move || Ok(words::of(&[&title, &seen(&body)]))).await?;
    let mut parts = parts.into_iter();
    sqlx::query(
        "INSERT INTO page_words (page_id, words) VALUES ($1, array_to_tsvector($2))
         ON CONFLICT (page_id) DO UPDATE SET words = EXCLUDED.words, more = '{}'",
    )
    .bind(page)
    .bind(parts.next().unwrap_or_default())
    .execute(&mut *conn)
    .await?;
    for part in parts {
        sqlx::query(
            "UPDATE page_words SET more = more || array_to_tsvector($2) WHERE page_id = $1",
        )
        .bind(page)
        .bind(part)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The text around the first match in the body of each page, best pages
/// first until [`SNIPPET_BYTES`] are read.
async fn snippets(
    conn: &mut PgConnection,
    key: &SecretKey,
    pages: &[Uuid],
    words: &words::Query,
) -> ApiResult<HashMap<Uuid, String>> {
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
    let words = words.clone();
    let mut cut: Vec<(Uuid, String)> = blocking(move || {
        let cut = bodies
            .into_iter()
            .filter_map(|(id, body)| Some((id, excerpt(&body, &words)?)));
        Ok(cut.collect())
    })
    .await?;
    let mut batch = pi::Batch::new();
    for (id, text) in &mut cut {
        batch.text(store::owner(*id, "body"), text);
    }
    batch.resolve(conn, key).await?;
    Ok(cut.into_iter().collect())
}

/// Part of what a reader sees of a stored `body`, around the first of the
/// `words` that is in it, on one line. Never part of a reference to a personal
/// value: it would not be recognized as one.
fn excerpt(body: &str, words: &words::Query) -> Option<String> {
    let body = &seen(body);
    let at = words.find(body)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(body: &str, word: &str) -> Option<String> {
        excerpt(body, &words::Query::new(word))
    }

    #[test]
    fn an_excerpt_is_around_the_match_on_one_line() {
        assert_eq!(
            cut("# One\n\ntwo  Three", "three").as_deref(),
            Some("One two Three")
        );
        assert_eq!(cut("nothing", "three"), None);
        assert_eq!(cut("ÄÖÜ straße", "aö").as_deref(), Some("ÄÖÜ straße"));
        let long = format!("{}needle{}", "a ".repeat(500), " b".repeat(500));
        let text = cut(&long, "needle").unwrap();
        assert!(text.starts_with('…') && text.ends_with('…') && text.contains("needle"));
        assert!(text.chars().count() <= SNIPPET_LEN + 2, "{text}");
    }

    /// The excerpt is cut from the very text whose words are kept.
    #[test]
    fn an_excerpt_shows_what_a_reader_sees() {
        let id = Uuid::now_v7();
        let body = format!(
            "Intro **needle**\n\n::file[salary-review.pdf]{{ref={id}}}\n\n\
             :::figure{{align=right width=50}}\n![sketch](/api/v1/attachments/{id}/content)\n\
             The caption\n:::\n\nSee [the report](https://example.com/turbine)."
        );
        let all = "Intro needle salary-review.pdf sketch The caption See the report.";
        for word in ["needle", "salary", "sketch", "caption", "report"] {
            assert_eq!(cut(&body, word).as_deref(), Some(all), "{word}");
        }
        for word in ["figure", "align", "file", "turbine", "attachments"] {
            assert_eq!(cut(&body, word), None, "{word}");
        }
    }

    #[test]
    fn an_excerpt_never_cuts_a_reference() {
        let reference = reference::encode(Uuid::now_v7());
        for shift in 0..300 {
            let body = format!(
                "{0}{reference}{0} needle {0}{reference}{0}",
                "x".repeat(shift)
            );
            let text = cut(&body, "needle").unwrap();
            let rest = text.replace(&reference, "");
            assert!(!rest.contains(reference::is_part), "{shift}: {text:?}");
        }
    }
}
