// SPDX-License-Identifier: MPL-2.0

//! The addresses of pages:
//! `/projects/<KEY>/pages/<slug>/<slug>/<slug>-<short id>`, and
//! `/p/<short id>` that never changes. The web UI builds and reads the same
//! ones; both are tested with `tests/fixtures/page_paths.json`.

use std::collections::HashSet;

use crate::{
    percent::{decode_segment, encode_segment},
    pi,
};

/// Characters in a slug.
pub const MAX_SLUG: usize = 80;
const SHORT_ID: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";
const SHORT_ID_LEN: usize = 8;

/// What the pages of a path belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Base {
    /// A project, by its key.
    Project(String),
    /// A personal space, by its name.
    Space(String),
}

impl Base {
    fn path(&self) -> String {
        match self {
            Self::Project(key) => format!("/projects/{}/pages", encode_segment(key)),
            Self::Space(name) => format!("/u/{}", encode_segment(name)),
        }
    }
}

/// The path of a page: `slugs` from the top level down to the page itself.
pub fn build<'a>(base: &Base, slugs: impl IntoIterator<Item = &'a str>, short_id: &str) -> String {
    let mut path = base.path();
    for slug in slugs {
        path.push('/');
        path.push_str(&encode_segment(slug));
    }
    path.push('-');
    path.push_str(short_id);
    path
}

/// What a path names.
#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    /// `/p/<short id>`
    Permanent(String),
    /// The slugs below a base, the last one perhaps with a short id.
    In { base: Base, slugs: Vec<String> },
}

/// Read a path, encoded or not. `None` if it is not the path of a page.
pub fn parse(path: &str) -> Option<Link> {
    let segments: Vec<String> = path
        .strip_prefix('/')?
        .trim_end_matches('/')
        .split('/')
        .take(super::MAX_DEPTH + 4)
        .map(decode_segment)
        .collect::<Option<_>>()?;
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let (base, slugs) = match segments.as_slice() {
        ["p", id] => return is_short_id(id).then(|| Link::Permanent((*id).to_owned())),
        ["projects", key, "pages", slugs @ ..] => (Base::Project((*key).to_owned()), slugs),
        ["u", name, slugs @ ..] => (Base::Space((*name).to_owned()), slugs),
        _ => return None,
    };
    ((1..=super::MAX_DEPTH).contains(&slugs.len())).then(|| Link::In {
        base,
        slugs: slugs.iter().map(|s| (*s).to_owned()).collect(),
    })
}

/// Split `<slug>-<short id>`.
pub fn split_id(segment: &str) -> Option<(&str, &str)> {
    segment
        .rsplit_once('-')
        .filter(|(slug, id)| !slug.is_empty() && is_short_id(id))
}

/// The short id that `path`, the path of a page, ends with, as a part of it.
pub fn short_id_in(path: &str) -> Option<&str> {
    let id = match parse(path)? {
        Link::Permanent(id) => id,
        Link::In { slugs, .. } => split_id(slugs.last()?)?.1.to_owned(),
    };
    let path = path.trim_end_matches('/');
    let at = path.strip_suffix(&*id)?.len();
    Some(&path[at..])
}

pub fn is_short_id(s: &str) -> bool {
    s.len() == SHORT_ID_LEN
        && s.bytes().all(|b| SHORT_ID.contains(&b))
        && s.bytes().any(|b| b.is_ascii_digit())
}

/// A random short id. At least one digit, so that it is never a word.
pub fn new_short_id() -> String {
    loop {
        let id: String = (0..SHORT_ID_LEN)
            .map(|_| char::from(SHORT_ID[rand::random_range(..SHORT_ID.len())]))
            .collect();
        if is_short_id(&id) {
            return id;
        }
    }
}

/// `text` as a slug: lowercase letters and digits of any script, with `-`
/// between them. `None` if it has none. Slugs are not encrypted, so an address
/// in `text` leaves only the word `email`.
pub fn slug_of(text: &str) -> Option<String> {
    let mut slug = String::new();
    let mut length = 0;
    let mut gap = false;
    for c in pi::redact(text).to_lowercase().chars() {
        if !pi::is_word(c) {
            gap = length > 0;
            continue;
        }
        // A separator only with the character after it: none at the end.
        let needed = 1 + usize::from(gap);
        if length + needed > MAX_SLUG {
            break;
        }
        if gap {
            slug.push('-');
        }
        slug.push(c);
        length += needed;
        gap = false;
    }
    (!slug.is_empty()).then_some(slug)
}

/// Whether `slug` can be in an address: what [`slug_of`] makes.
pub fn is_slug(slug: &str) -> bool {
    (1..=MAX_SLUG).contains(&slug.chars().count())
        && slug.chars().all(|c| c == '-' || pi::is_word(c))
        && !slug.chars().any(char::is_uppercase)
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

/// The slug of a page called `title`.
pub fn slugify(title: &str) -> String {
    slug_of(title).unwrap_or_else(|| "untitled".to_owned())
}

/// `slug`, or the first of `slug-2`, `slug-3`, ... that is not taken.
pub(super) fn free(slug: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(slug) {
        return slug.to_owned();
    }
    let mut n = 2u32;
    loop {
        let suffix = format!("-{n}");
        let kept: String = slug.chars().take(MAX_SLUG - suffix.len()).collect();
        let candidate = format!("{}{suffix}", kept.trim_end_matches('-'));
        if !taken.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/page_paths.json")).unwrap()
    }

    fn text<'a>(v: &'a Value, field: &str) -> &'a str {
        v[field].as_str().unwrap_or_else(|| panic!("{field}: {v}"))
    }

    fn texts(v: &Value) -> Vec<String> {
        serde_json::from_value(v.clone()).unwrap()
    }

    fn base(v: &Value) -> Base {
        match v["project"].as_str() {
            Some(key) => Base::Project(key.to_owned()),
            None => Base::Space(text(v, "space").to_owned()),
        }
    }

    #[test]
    fn slugs() {
        for v in vectors()["slugs"].as_array().unwrap() {
            let slug = slugify(text(v, "title"));
            assert_eq!(slug, text(v, "slug"), "{v}");
            assert!(slug.chars().count() <= MAX_SLUG);
            // A slug is its own slug.
            assert_eq!(slugify(&slug), slug);
        }
    }

    #[test]
    fn what_is_a_slug() {
        for slug in ["a", "a-2", "größe", &"a".repeat(MAX_SLUG)] {
            assert!(is_slug(slug), "{slug}");
        }
        let long = "a".repeat(MAX_SLUG + 1);
        for slug in [
            "", "-a", "a-", "a/b", "a b", "..", "A", "a@b.c", "a\0", &long,
        ] {
            assert!(!is_slug(slug), "{slug}");
        }
    }

    #[test]
    fn free_slugs() {
        for v in vectors()["free"].as_array().unwrap() {
            let taken = texts(&v["taken"]).into_iter().collect();
            assert_eq!(free(text(v, "slug"), &taken), text(v, "free"), "{v}");
        }
    }

    #[test]
    fn paths() {
        for v in vectors()["paths"].as_array().unwrap() {
            let slugs = texts(&v["slugs"]);
            let path = build(
                &base(v),
                slugs.iter().map(String::as_str),
                text(v, "short_id"),
            );
            assert_eq!(path, text(v, "path"));
            let Some(Link::In {
                base: b,
                slugs: read,
            }) = parse(&path)
            else {
                panic!("{path}")
            };
            assert_eq!(b, base(v));
            let (last, above) = read.split_last().unwrap();
            assert_eq!(above, &slugs[..slugs.len() - 1]);
            assert_eq!(
                split_id(last),
                Some((slugs.last().unwrap().as_str(), text(v, "short_id")))
            );
        }
    }

    #[test]
    fn reading_paths() {
        for v in vectors()["read"].as_array().unwrap() {
            let expected = if let Some(id) = v["permanent"].as_str() {
                Some(Link::Permanent(id.to_owned()))
            } else if v["slugs"].is_array() {
                Some(Link::In {
                    base: base(v),
                    slugs: texts(&v["slugs"]),
                })
            } else {
                None
            };
            assert_eq!(parse(text(v, "path")), expected, "{v}");
        }
        for v in vectors()["last_segments"].as_array().unwrap() {
            let split = v["short_id"].as_str().map(|id| (text(v, "slug"), id));
            assert_eq!(split_id(text(v, "segment")), split, "{v}");
        }
    }

    #[test]
    fn short_ids_are_valid_and_differ() {
        let ids: HashSet<String> = (0..1000).map(|_| new_short_id()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|id| is_short_id(id)));
    }
}
