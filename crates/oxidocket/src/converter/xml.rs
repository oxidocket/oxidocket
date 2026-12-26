// SPDX-License-Identifier: MPL-2.0

//! Read XML and write it again, so that whoever reads the copy cannot see
//! anything in it that we did not. Only elements and attributes of known
//! namespaces are kept, and of these what the [`Rules`] allow.
//!
//! A name is looked up once, by its namespace. From then on it is the pair of
//! our own prefix and the local name, and so it is written: the prefixes and
//! declarations of the document are never used again. Two attributes that are
//! the same in this sense are refused, whatever they are called.
//!
//! Refused too: another encoding than UTF-8, a document type, entities, a tag
//! that is not closed. Comments and processing instructions are left out.

use std::{borrow::Cow, collections::HashSet};

use quick_xml::{
    XmlVersion,
    events::{BytesDecl, BytesStart, Event},
    name::{QName, ResolveResult},
    reader::NsReader,
};

use super::zip::{Budget, Content, MAX_TOKEN, Refused, Unpacked};

const MAX_DEPTH: usize = 512;
const MAX_ATTRIBUTES: usize = 512;
const MAX_NAMESPACES: usize = 256;
/// The prefix and namespace of `xml:space` and `xml:lang`. It is never declared.
const XML: (&str, &str) = ("xml", "http://www.w3.org/XML/1998/namespace");

/// A namespace that is kept: our prefix, and the URIs that stand for it. The
/// first is the one we write.
pub type Namespace = (&'static str, &'static [&'static str]);

/// An attribute with its value as it is meant, without entities.
pub struct Attribute<'a> {
    /// Our prefix for its namespace. `""`: none.
    pub ns: &'static str,
    pub name: &'a str,
    pub value: Cow<'a, str>,
}

/// The namespaces at an element.
pub struct Scope<'a> {
    reader: &'a NsReader<Unpacked<'a>>,
    known: &'static [Namespace],
}

impl Scope<'_> {
    /// What the prefix of the document stands for.
    pub fn uri(&self, prefix: &str) -> Option<String> {
        let name = format!("{prefix}:x");
        match self.reader.resolver().resolve_attribute(QName(&name)).0 {
            ResolveResult::Bound(ns) => Some(ns.into_inner().to_owned()),
            _ => None,
        }
    }

    /// Our prefix for the same namespace, if it is kept.
    pub fn prefix(&self, prefix: &str) -> Option<&'static str> {
        known(self.known, &self.uri(prefix)?)
    }
}

/// What is kept.
pub trait Rules {
    const NAMESPACES: &'static [Namespace];

    /// Whether the document may begin with this element.
    fn root(&self, ns: &str, name: &str) -> bool;

    /// Whether to keep this element with what is in it. May take attributes
    /// away or change them.
    fn element(
        &mut self,
        ns: &str,
        name: &str,
        attributes: &mut Vec<Attribute>,
        scope: &Scope,
    ) -> Result<bool, Refused>;

    /// Whether an attribute may be written. Asked last, about each attribute as
    /// it will stand in the copy: one that names something must name what we
    /// put into the new file. If not, `element` missed it, and the document is
    /// refused.
    fn address(&self, ns: &str, attribute: &Attribute) -> bool;
}

/// Where the copy goes.
pub trait Output {
    fn push(&mut self, text: &str) -> Result<(), Refused>;
}

impl Output for Content<'_> {
    fn push(&mut self, text: &str) -> Result<(), Refused> {
        self.write(text.as_bytes())
    }
}

/// For rules that only look.
pub struct Nowhere;

impl Output for Nowhere {
    fn push(&mut self, _: &str) -> Result<(), Refused> {
        Ok(())
    }
}

fn known(namespaces: &'static [Namespace], uri: &str) -> Option<&'static str> {
    namespaces
        .iter()
        .find(|(_, uris)| uris.contains(&uri))
        .map(|(prefix, _)| *prefix)
}

/// Copy what `rules` allow.
pub fn copy<R: Rules>(
    input: Unpacked,
    budget: &Budget,
    rules: &mut R,
    out: &mut impl Output,
) -> Result<(), Refused> {
    let mut reader = NsReader::from_reader(input);
    reader
        .resolver_mut()
        .set_max_namespace_bindings(MAX_NAMESPACES);
    out.push("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n")?;
    let mut buffer = Vec::new();
    // Of each open element: the length of its tag, and our name for it. The
    // reader keeps the names and namespaces of all of them.
    let mut open: Vec<(usize, Option<String>)> = Vec::new();
    let mut held = 0;
    // The depth of the element that is left out now, with all in it.
    let mut skipped = None;
    let mut begun = false;
    let mut first = true;
    loop {
        buffer.clear();
        reader.get_mut().next_token();
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|_| budget.or(Refused::Broken))?;
        let inside = !open.is_empty();
        let kept = inside && skipped.is_none();
        match event {
            Event::Start(tag) => {
                if !inside && std::mem::replace(&mut begun, true) {
                    return Err(Refused::Broken);
                }
                held += tag.len();
                if open.len() == MAX_DEPTH || held > MAX_TOKEN {
                    return Err(Refused::TooMuch);
                }
                let name = if skipped.is_none() {
                    let name = element(&reader, &tag, !inside, rules, out, ">")?;
                    if name.is_none() {
                        skipped = Some(open.len());
                    }
                    name
                } else {
                    None
                };
                open.push((tag.len(), name));
            }
            Event::Empty(tag) => {
                if !inside && std::mem::replace(&mut begun, true) {
                    return Err(Refused::Broken);
                }
                if skipped.is_none() {
                    element(&reader, &tag, !inside, rules, out, "/>")?;
                }
            }
            Event::End(_) => {
                let (length, name) = open.pop().ok_or(Refused::Broken)?;
                held -= length;
                if let Some(name) = name {
                    for text in ["</", &name, ">"] {
                        out.push(text)?;
                    }
                } else if skipped == Some(open.len()) {
                    skipped = None;
                }
            }
            Event::Text(text) => {
                if kept {
                    escape(&text.xml10_content(), false, out)?;
                } else if !inside && !text.trim().is_empty() {
                    return Err(Refused::Broken);
                }
            }
            Event::CData(text) if inside => {
                if kept {
                    escape(&text.xml10_content(), false, out)?;
                }
            }
            Event::GeneralRef(reference) if inside => {
                let c = match &*reference {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => reference
                        .resolve_char_ref()
                        .ok()
                        .flatten()
                        .ok_or(Refused::Broken)?,
                };
                if kept {
                    escape(c.encode_utf8(&mut [0; 4]), false, out)?;
                }
            }
            Event::Decl(declaration) if first && ordinary(&declaration) => {}
            Event::Comment(_) | Event::PI(_) => {}
            Event::Eof if begun && !inside => return Ok(()),
            Event::DocType(_)
            | Event::Decl(_)
            | Event::CData(_)
            | Event::GeneralRef(_)
            | Event::Eof => return Err(Refused::Broken),
        }
        first = false;
    }
}

/// Whether it says XML 1.0 and UTF-8.
fn ordinary(declaration: &BytesDecl) -> bool {
    let utf8 = match declaration.encoding() {
        None => true,
        Some(Ok(name)) => name.eq_ignore_ascii_case("utf-8"),
        Some(Err(_)) => false,
    };
    utf8 && matches!(declaration.version(), Ok(v) if v == "1.0")
}

/// Write a tag, unless it is left out. The name it has in the copy.
fn element<R: Rules>(
    reader: &NsReader<Unpacked>,
    tag: &BytesStart,
    root: bool,
    rules: &mut R,
    out: &mut impl Output,
    end: &str,
) -> Result<Option<String>, Refused> {
    let ours = |uri: &str| {
        if uri == XML.1 {
            Some(XML.0)
        } else {
            known(R::NAMESPACES, uri)
        }
    };
    let resolver = reader.resolver();
    let (found, name) = resolver.resolve_element(tag.name());
    let ns = match found {
        ResolveResult::Bound(uri) => ours(uri.into_inner()),
        ResolveResult::Unbound => Some(""),
        ResolveResult::Unknown(_) => None,
    };
    let name = name.into_inner();
    if root && !ns.is_some_and(|ns| rules.root(ns, name)) {
        return Err(Refused::Broken);
    }

    let mut attributes = Vec::new();
    // As they are written, and by what they mean.
    let mut written = HashSet::new();
    let mut meant = HashSet::new();
    for attribute in tag.attributes().with_checks(false) {
        let attribute = attribute.map_err(|_| Refused::Broken)?;
        if written.len() == MAX_ATTRIBUTES {
            return Err(Refused::TooMuch);
        }
        if !written.insert(attribute.key.into_inner()) {
            return Err(Refused::Broken);
        }
        if attribute.key.as_namespace_binding().is_some() {
            continue;
        }
        let (found, name) = resolver.resolve_attribute(attribute.key);
        let name = name.into_inner();
        let (ns, uri) = match found {
            ResolveResult::Bound(uri) => (ours(uri.into_inner()), uri.into_inner()),
            ResolveResult::Unbound => (Some(""), ""),
            ResolveResult::Unknown(_) => continue,
        };
        // Two URIs can stand for one namespace.
        if !meant.insert((ns.unwrap_or(uri), name)) {
            return Err(Refused::Broken);
        }
        let value = attribute
            .normalized_value(XmlVersion::Explicit1_0)
            .map_err(|_| Refused::Broken)?;
        if let Some(ns) = ns
            && plain(name)
        {
            attributes.push(Attribute { ns, name, value });
        }
    }
    let Some(ns) = ns.filter(|_| plain(name)) else {
        return Ok(None);
    };
    let scope = Scope {
        reader,
        known: R::NAMESPACES,
    };
    if !rules.element(ns, name, &mut attributes, &scope)? {
        return Ok(None);
    }
    if !attributes.iter().all(|a| rules.address(ns, a)) {
        return Err(Refused::Broken);
    }
    let name = written_name(ns, name);
    out.push("<")?;
    out.push(&name)?;
    if root {
        for (prefix, uris) in R::NAMESPACES {
            for text in [" xmlns:", prefix, "=\"", uris[0], "\""] {
                out.push(text)?;
            }
        }
    }
    for a in &attributes {
        for text in [" ", &written_name(a.ns, a.name), "=\""] {
            out.push(text)?;
        }
        escape(&a.value, true, out)?;
        out.push("\"")?;
    }
    out.push(end)?;
    Ok(Some(name))
}

fn written_name(ns: &str, name: &str) -> String {
    if ns.is_empty() {
        name.to_owned()
    } else {
        format!("{ns}:{name}")
    }
}

/// A name as the formats we know have them, without a prefix.
pub fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Write `text` so that every reader gets exactly this.
fn escape(text: &str, attribute: bool, out: &mut impl Output) -> Result<(), Refused> {
    // Where what is not written yet begins.
    let mut start = 0;
    for (at, c) in text.char_indices() {
        let instead = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' if attribute => "&quot;",
            '\r' => "&#13;",
            '\n' if attribute => "&#10;",
            '\t' if attribute => "&#9;",
            '\n' | '\t' => continue,
            // Characters that XML does not have.
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => return Err(Refused::Broken),
            _ => continue,
        };
        out.push(&text[start..at])?;
        out.push(instead)?;
        start = at + c.len_utf8();
    }
    out.push(&text[start..])
}

#[cfg(test)]
mod tests {
    use super::{
        super::zip::{Archive, Writer},
        *,
    };

    /// Knows the namespace `k`, and does not keep `k:bad` and `at`.
    struct Known;

    impl Rules for Known {
        const NAMESPACES: &'static [Namespace] = &[("known", &["k", "old"])];

        fn root(&self, ns: &str, name: &str) -> bool {
            (ns, name) == ("known", "root")
        }

        fn address(&self, ns: &str, attribute: &Attribute) -> bool {
            assert_eq!(ns, "known");
            attribute.value != "outside"
        }

        fn element(
            &mut self,
            ns: &str,
            name: &str,
            attributes: &mut Vec<Attribute>,
            _: &Scope,
        ) -> Result<bool, Refused> {
            attributes.retain(|a| a.name != "at");
            Ok(ns == "known" && name != "bad")
        }
    }

    impl Output for String {
        fn push(&mut self, text: &str) -> Result<(), Refused> {
            self.push_str(text);
            Ok(())
        }
    }

    fn copied(xml: &[u8]) -> Result<String, Refused> {
        let budget = Budget::new();
        let mut zip = Writer::new(1 << 26, &budget);
        zip.member("a", |out| out.write(xml)).unwrap();
        let zip = zip.finish().unwrap();
        let budget = Budget::new();
        let member = Archive::new(&zip).unwrap().open("a", &budget).unwrap();
        let mut out = String::new();
        copy(member, &budget, &mut Known, &mut out)?;
        Ok(out.split_once("?>\n").unwrap().1.to_owned())
    }

    #[test]
    fn only_what_is_known_is_kept() {
        for (xml, expected) in [
            ("<root xmlns='k'/>", "<known:root xmlns:known=\"k\"/>"),
            (
                "\u{feff}<?xml version='1.0' encoding='utf-8'?>\n<!-- a --><a:root xmlns:a='k' xmlns:b='u'><?p?><b:x>1<a:y/></b:x><a:y b:c='1' c='2' at='3'>4</a:y><a:bad>5<a:bad/></a:bad>6</a:root>\n",
                "<known:root xmlns:known=\"k\"><known:y c=\"2\">4</known:y>6</known:root>",
            ),
            // Not known: no namespace, and one that is taken away again.
            (
                "<a:root xmlns:a='k'><x/><a:y xmlns:a='u'><a:y/></a:y><a:z/></a:root>",
                "<known:root xmlns:known=\"k\"><known:z/></known:root>",
            ),
            // Its own prefixes do not matter, nor which URI it has.
            (
                "<known:root xmlns:known='old' xmlns:b='k'><b:y b:c='1' c='2' xml:space='preserve' known:d='3'><y xmlns='k'/></b:y></known:root>",
                "<known:root xmlns:known=\"k\"><known:y known:c=\"1\" c=\"2\" xml:space=\"preserve\" known:d=\"3\"><known:y/></known:y></known:root>",
            ),
            // Everything that could be read in two ways is written in one.
            (
                "<root xmlns='k' q=\"'&quot;&#60;&#9;\t>\"><![CDATA[<bad>&amp;]]>&lt;&#x26;&gt;\r\n&#13;</root>",
                "<known:root xmlns:known=\"k\" q=\"'&quot;&lt;&#9; &gt;\">&lt;bad&gt;&amp;amp;&lt;&amp;&gt;\n&#13;</known:root>",
            ),
        ] {
            assert_eq!(copied(xml.as_bytes()).as_deref(), Ok(expected), "{xml}");
        }
    }

    #[test]
    fn what_could_be_read_in_another_way_is_refused() {
        let deep = |n: usize| {
            let (open, close) = ("<a>".repeat(n), "</a>".repeat(n));
            format!("<root xmlns='k'>{open}{close}</root>")
        };
        assert!(copied(deep(MAX_DEPTH - 1).as_bytes()).is_ok());
        let numbered = |n: usize, text: &dyn Fn(usize) -> String| -> String {
            (0..=n).map(text).collect::<Vec<_>>().concat()
        };
        let many = numbered(MAX_ATTRIBUTES, &|n| format!(" a{n}='1'"));
        let bindings = numbered(MAX_NAMESPACES, &|n| format!(" xmlns:a{n}='k'"));
        for (xml, why) in [
            (
                "<?xml version='1.0' encoding='UTF-7'?><root xmlns='k'/>".into(),
                Refused::Broken,
            ),
            (
                "<?xml version='1.0' encoding='utf-16'?><root xmlns='k'/>".into(),
                Refused::Broken,
            ),
            (
                "<?xml version='1.1'?><root xmlns='k'/>".into(),
                Refused::Broken,
            ),
            (
                " <?xml version='1.0'?><root xmlns='k'/>".into(),
                Refused::Broken,
            ),
            ("<!DOCTYPE root><root xmlns='k'/>".into(), Refused::Broken),
            ("<root xmlns='k'>&x;</root>".into(), Refused::Broken),
            ("<root xmlns='k' a='&x;'/>".into(), Refused::Broken),
            ("<root xmlns='k' a='1' a='2'/>".into(), Refused::Broken),
            // The same attribute twice: by prefixes for one URI, by URIs for
            // one namespace, and where we do not know the namespace.
            (
                "<root xmlns='k' xmlns:a='k' xmlns:b='k' a:c='1' b:c='2'/>".into(),
                Refused::Broken,
            ),
            (
                "<root xmlns='k' xmlns:a='k' xmlns:b='old' a:c='1' b:c='2'/>".into(),
                Refused::Broken,
            ),
            (
                "<root xmlns='k' xmlns:a='u' xmlns:b='u' a:c='1' b:c='2'/>".into(),
                Refused::Broken,
            ),
            // One that the rules should have taken away.
            (
                "<root xmlns='k'><a b='outside'/></root>".into(),
                Refused::Broken,
            ),
            ("<root xmlns='k'>&#1;</root>".into(), Refused::Broken),
            ("<root xmlns='k'><a></b></root>".into(), Refused::Broken),
            ("<root xmlns='k'><a>".into(), Refused::Broken),
            ("<root xmlns='k'/><root xmlns='k'/>".into(), Refused::Broken),
            ("<root xmlns='k'/>x".into(), Refused::Broken),
            ("<other xmlns='k'/>".into(), Refused::Broken),
            ("<root/>".into(), Refused::Broken),
            (String::new(), Refused::Broken),
            (deep(MAX_DEPTH), Refused::TooMuch),
            (
                {
                    let name = "a".repeat(MAX_TOKEN / 4);
                    format!("<root xmlns='k'>{}", format!("<{name}>").repeat(5))
                },
                Refused::TooMuch,
            ),
            (format!("<root xmlns='k'{many}/>"), Refused::TooMuch),
            (format!("<root xmlns='k'{bindings}/>"), Refused::Broken),
            (
                format!(
                    "<root xmlns='k'>{}</root>",
                    "a".repeat(MAX_TOKEN + (1 << 20))
                ),
                Refused::TooMuch,
            ),
        ] {
            let start: String = xml.chars().take(80).collect();
            assert_eq!(copied(xml.as_bytes()), Err(why), "{start}");
        }
        for bytes in [&b"<root xmlns='k'>\xff</root>"[..], b"\xff\xfe<\0r\0"] {
            assert_eq!(copied(bytes), Err(Refused::Broken));
        }
    }
}
