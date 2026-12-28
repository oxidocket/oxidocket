// SPDX-License-Identifier: MPL-2.0

//! Looking on in a text that is read mark by mark.
//!
//! Anybody can save a text of 200,000 marks. If one mark in it makes us look at
//! all the rest, for its end or only for a space, reading takes hours of work
//! instead of milliseconds. So the readers of Markdown (`portability::text`,
//! `portability::layout`, `portability::references`, `work::markdown_refs`,
//! `search::seen`) look on only with [`Look`], which
//! counts how far. Their tests compare the work for a text and for one four
//! times as long, and `readers_look_on_only_in_ways_that_count` keeps the
//! uncounted ways of `str` out of them.

/// Some characters: one, several, or those that a function says.
pub(crate) trait Chars {
    fn is(&self, c: char) -> bool;
}

impl Chars for char {
    fn is(&self, c: char) -> bool {
        *self == c
    }
}

impl<const N: usize> Chars for [char; N] {
    fn is(&self, c: char) -> bool {
        self.contains(&c)
    }
}

impl<F: Fn(char) -> bool> Chars for F {
    fn is(&self, c: char) -> bool {
        self(c)
    }
}

pub(crate) trait Look {
    /// Where the first of these characters is.
    fn to(&self, these: impl Chars) -> Option<usize>;
    /// The text up to the first of these characters, or all of it.
    fn until(&self, these: impl Chars) -> &str;
    /// The length of the run of these characters that the text starts with.
    fn run(&self, these: impl Chars) -> usize;
    /// The text after that run.
    fn skip(&self, these: impl Chars) -> &str;
    /// The text without the run of these characters that it ends with.
    fn drop_end(&self, these: impl Chars) -> &str;
    /// The text without whitespace around it.
    fn core(&self) -> &str;
    /// Whether there is nothing but whitespace.
    fn blank(&self) -> bool;
    fn has(&self, these: impl Chars) -> bool;
    /// Whether the text `part` is in it.
    fn has_text(&self, part: &str) -> bool;
    /// The first characters, at most `most`.
    fn first(&self, most: usize) -> &str;
}

impl Look for str {
    fn to(&self, these: impl Chars) -> Option<usize> {
        let at = self.find(|c| these.is(c));
        looked(at.map_or(self.len(), |at| at + 1));
        at
    }

    fn until(&self, these: impl Chars) -> &str {
        &self[..self.to(these).unwrap_or(self.len())]
    }

    fn run(&self, these: impl Chars) -> usize {
        self.to(|c| !these.is(c)).unwrap_or(self.len())
    }

    fn skip(&self, these: impl Chars) -> &str {
        &self[self.run(these)..]
    }

    fn drop_end(&self, these: impl Chars) -> &str {
        let rest = self.trim_end_matches(|c| these.is(c));
        looked(self.len() - rest.len() + 1);
        rest
    }

    fn core(&self) -> &str {
        self.skip(char::is_whitespace).drop_end(char::is_whitespace)
    }

    fn blank(&self) -> bool {
        !self.has(|c: char| !c.is_whitespace())
    }

    fn has(&self, these: impl Chars) -> bool {
        self.to(these).is_some()
    }

    fn has_text(&self, part: &str) -> bool {
        looked(self.len());
        self.contains(part)
    }

    fn first(&self, most: usize) -> &str {
        let end = self.char_indices().nth(most);
        &self[..looked(end.map_or(self.len(), |(at, _)| at))]
    }
}

/// The last of `all` that is `wanted`.
pub(crate) fn last<T>(all: &[T], wanted: impl Fn(&T) -> bool) -> Option<usize> {
    let at = all.iter().rposition(wanted);
    looked(all.len() - at.unwrap_or(0));
    at
}

/// Say how far was looked, for the tests.
pub(crate) fn looked(far: usize) -> usize {
    #[cfg(test)]
    STEPS.set(STEPS.get() + far);
    far
}

#[cfg(test)]
thread_local! {
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far `read` looks, all together.
#[cfg(test)]
pub(crate) fn steps(read: impl FnOnce()) -> usize {
    STEPS.set(0);
    read();
    STEPS.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_no_further_than_it_says() {
        let text = "  é—x; y  ";
        assert_eq!((text.to(';'), text.until(['x', ';'])), (Some(8), "  é—"));
        assert_eq!((text.run(' '), text.skip(' ')), (2, "é—x; y  "));
        assert_eq!((text.drop_end(' '), text.core()), ("  é—x; y", "é—x; y"));
        assert_eq!((text.first(3), text.first(99)), ("  é", text));
        assert!(text.has('x') && !text.has('z') && text.has_text("; y"));
        assert!(" \n".blank() && "".blank() && !text.blank());
        assert_eq!(last(&[1, 2, 1, 3], |n| *n == 1), Some(2));
        let steps_of = |read: &dyn Fn() -> bool| steps(|| assert!(read()));
        assert_eq!(steps_of(&|| text.to(';').is_some()), 9);
        assert_eq!(steps_of(&|| text.to('?').is_none()), text.len());
        assert_eq!(steps_of(&|| text.first(3).len() == 4), 4);
    }

    #[test]
    fn readers_look_on_only_in_ways_that_count() {
        let uncounted = [
            ".find(",
            ".rfind(",
            ".position(",
            ".rposition(",
            ".contains(",
            ".split_once(",
            ".rsplit",
            ".splitn(",
            ".split_at_checked(",
            ".split_terminator(",
            ".take_while(",
            ".skip_while(",
            ".trim",
            ".matches(",
            ".match_indices(",
            ".nth(",
            ".lines(",
            ".bytes().all(",
            ".bytes().any(",
            ".chars().all(",
            ".chars().any(",
            ".chars().count(",
        ];
        for (name, source) in [
            ("text.rs", include_str!("text.rs")),
            ("lists.rs", include_str!("lists.rs")),
            ("html.rs", include_str!("html.rs")),
            ("layout.rs", include_str!("layout.rs")),
            ("references.rs", include_str!("references.rs")),
            ("markdown_refs.rs", include_str!("../work/markdown_refs.rs")),
            ("seen.rs", include_str!("../search/seen.rs")),
        ] {
            let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
            // A call can start on the next line.
            let code: String = code
                .lines()
                .map(|l| l.split("//").next().unwrap().trim())
                .collect();
            // A set and ranges, not texts.
            let code = ["self.labels", "=9)", "=6)", "=32)"]
                .iter()
                .fold(code, |code, all| {
                    code.replace(&format!("{all}.contains("), "")
                });
            for way in uncounted {
                assert!(!code.contains(way), "{name} has {way}…): see `Look`");
            }
        }
    }
}
