// SPDX-License-Identifier: MPL-2.0

//! The files that a text refers to, in the answer that has the text: so whoever
//! shows it knows their names and which of them are not there, without asking
//! for each.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::PgExecutor;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Reader, positions, store};
use crate::{crypto::SecretKey, error::ApiResult};

/// The most files of one text.
const OF_TEXT: usize = 200;
/// The most files of all texts of an answer.
const OF_ANSWER: usize = 1_000;

/// A file that a text refers to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TextFile {
    pub id: Uuid,
    /// False if it was deleted, or if you cannot read it. The answer does not say
    /// which, and has nothing else about it.
    pub available: bool,
    #[serde(flatten)]
    pub file: Option<FileSummary>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FileSummary {
    pub name: String,
    /// Found from the content, whatever the name says.
    pub media_type: String,
    pub size_bytes: i64,
    /// Browsers may show it; anything else is a download.
    pub inline: bool,
    pub content_url: String,
}

/// Something with a text of people in it, which can refer to files.
pub trait HasText {
    fn text(&self) -> &str;
}

/// A text with its files.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WithFiles<T> {
    #[serde(flatten)]
    pub item: T,
    /// The files that the text refers to, each once, in the order of the text.
    pub attachments: Vec<TextFile>,
    /// False if the text refers to more files than are listed (200 of a text, 1,000 of
    /// all texts in an answer). Then nothing is known of a file that is not listed:
    /// ask `GET /attachments/{id}` for it.
    pub attachments_complete: bool,
}

/// The files of `text` in their order, each once.
fn in_order(text: &str) -> Vec<Uuid> {
    let mut found = positions(text);
    found.sort_unstable();
    let mut seen = HashSet::new();
    let ids = found.into_iter().map(|(_, id)| id);
    ids.filter(|id| seen.insert(*id)).collect()
}

/// `items` with the files of their texts, as `reader` can read them.
pub async fn with_files<T: HasText>(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    reader: impl Into<Reader>,
    items: Vec<T>,
) -> ApiResult<Vec<WithFiles<T>>> {
    let mut left = OF_ANSWER;
    let named: Vec<(T, Vec<Uuid>, bool)> = items
        .into_iter()
        .map(|item| {
            let mut ids = in_order(item.text());
            let all = ids.len();
            ids.truncate(OF_TEXT.min(left));
            left -= ids.len();
            let complete = ids.len() == all;
            (item, ids, complete)
        })
        .collect();
    let mut wanted: Vec<Uuid> = named.iter().flat_map(|(_, ids, _)| ids).copied().collect();
    wanted.sort_unstable();
    wanted.dedup();
    let known: HashMap<Uuid, FileSummary> = if wanted.is_empty() {
        HashMap::new()
    } else {
        store::summaries(db, key, reader.into(), &wanted).await?
    };
    let list = |ids: Vec<Uuid>| {
        let files = ids.into_iter().map(|id| {
            let file = known.get(&id).cloned();
            TextFile {
                id,
                available: file.is_some(),
                file,
            }
        });
        files.collect()
    };
    Ok(named
        .into_iter()
        .map(|(item, ids, attachments_complete)| WithFiles {
            item,
            attachments: list(ids),
            attachments_complete,
        })
        .collect())
}

/// The same for one.
pub async fn one_with_files<T: HasText>(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    reader: impl Into<Reader>,
    item: T,
) -> ApiResult<WithFiles<T>> {
    let mut one = with_files(db, key, reader, vec![item]).await?;
    // (As many as were given.)
    Ok(one.remove(0))
}

impl FileSummary {
    pub(super) fn new(
        id: Uuid,
        name: String,
        media_type: String,
        size_bytes: i64,
        reader: Reader,
    ) -> Self {
        Self {
            name: reader.name(name),
            inline: super::media::is_inline(&media_type),
            media_type,
            size_bytes,
            content_url: reader.content_url(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::content_url, *};

    #[test]
    fn files_have_the_order_of_the_text() {
        let [a, b, c] = [3, 1, 2].map(Uuid::from_u128);
        let (link, block) = (content_url, |id| format!("::file[x]{{ref={id}}}"));
        let text = format!(
            "{}\n{}\n{} {}\n{}",
            block(a),
            link(b),
            link(a),
            link(c),
            block(b)
        );
        assert_eq!(in_order(&text), [a, b, c]);
        assert_eq!(in_order("none"), [] as [Uuid; 0]);
    }
}
