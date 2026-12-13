// SPDX-License-Identifier: MPL-2.0

//! Cursor pagination shared by every list endpoint.
//!
//! Request: `?limit=50&cursor=<opaque>`. Response: `{ "items": [...], "next_cursor": "..." | null }`.
//! Cursors are opaque base64url JSON of the last row's sort key — stable under
//! concurrent inserts, unlike offsets.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use utoipa::{IntoParams, ToSchema};

use crate::error::ApiError;

pub const DEFAULT_LIMIT: u32 = 50;
pub const MAX_LIMIT: u32 = 200;

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageParams {
    /// Page size, 1..=200 (default 50).
    pub limit: Option<u32>,
    /// Opaque cursor from a previous page's `next_cursor`.
    pub cursor: Option<String>,
}

impl PageParams {
    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
    }

    /// Decode the cursor into the caller's sort-key type.
    pub fn after<K: DeserializeOwned>(&self) -> Result<Option<K>, ApiError> {
        self.cursor
            .as_deref()
            .map(|c| {
                URL_SAFE_NO_PAD
                    .decode(c)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .ok_or_else(|| ApiError::invalid("cursor", "malformed cursor"))
            })
            .transpose()
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    /// Build a page from `limit + 1` fetched rows: the extra row only signals
    /// that more exist. `key` extracts the sort key of a row for the cursor.
    pub fn from_rows<K: Serialize>(mut rows: Vec<T>, limit: u32, key: impl Fn(&T) -> K) -> Self {
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = more
            .then(|| rows.last().map(|r| encode_cursor(&key(r))))
            .flatten();
        Self {
            items: rows,
            next_cursor,
        }
    }
}

/// A page plus the number of rows matching the filters, for lists where
/// counting is cheap (admin consoles show "N results").
#[derive(Debug, Serialize, ToSchema)]
pub struct CountedPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    /// Rows matching the filters across all pages.
    pub total: i64,
}

impl<T> CountedPage<T> {
    pub fn new(page: Page<T>, total: i64) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total,
        }
    }
}

pub fn encode_cursor<K: Serialize>(key: &K) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(key).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_cursors_round_trip() {
        let page = Page::from_rows(vec![1, 2, 3], 2, |n| *n);
        assert_eq!(page.items, vec![1, 2]);
        let params = PageParams {
            limit: Some(2),
            cursor: page.next_cursor,
        };
        assert_eq!(params.after::<i32>().unwrap(), Some(2));

        let last = Page::from_rows(vec![1, 2], 2, |n| *n);
        assert!(last.next_cursor.is_none());
    }

    #[test]
    fn limits_are_clamped_and_bad_cursors_rejected() {
        assert_eq!(
            PageParams {
                limit: Some(0),
                cursor: None
            }
            .limit(),
            1
        );
        assert_eq!(
            PageParams {
                limit: Some(9999),
                cursor: None
            }
            .limit(),
            MAX_LIMIT
        );
        assert_eq!(PageParams::default().limit(), DEFAULT_LIMIT);
        assert!(
            PageParams {
                limit: None,
                cursor: Some("!!".into())
            }
            .after::<i32>()
            .is_err()
        );
    }
}
