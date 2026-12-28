// SPDX-License-Identifier: MPL-2.0

//! Search: the OxiDocket Query Language ([`oql`]), issue search with keyset
//! pagination over any sort order ([`issues`], [`keyset`]), autocomplete
//! ([`suggest`]), global quick search ([`quick`], [`pages`]) and saved filters
//! ([`filters`]). Every query is restricted to the projects the caller can
//! see through `project_role_of`, resolved before any matching (see [`guard`]).

/// `POST` endpoints that only read (a search with a long query in the body):
/// maintenance mode lets them through like `GET`s (see `admin::maintenance`).
pub const READ_ONLY_POSTS: &[&str] = &["/api/v1/search/issues"];

pub mod boards;
pub mod error;
pub mod filters;
pub mod guard;
pub mod issues;
pub mod keyset;
pub mod names;
pub mod oql;
pub mod pages;
pub mod quick;
pub mod recent;
mod seen;
pub mod suggest;
pub mod words;

/// An ILIKE pattern matching text that starts with `q` (wildcards escaped).
pub fn prefix_pattern(q: &str) -> String {
    let anywhere = crate::work::issues::like_pattern(q);
    format!("{}%", &anywhere[1..anywhere.len() - 1])
}

#[cfg(test)]
mod tests {
    #[test]
    fn prefix_patterns_escape_wildcards() {
        assert_eq!(super::prefix_pattern("a%b_"), "a\\%b\\_%");
        assert_eq!(super::prefix_pattern(""), "%");
    }
}
