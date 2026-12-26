// SPDX-License-Identifier: MPL-2.0

//! Read XML and write it again, so that whoever reads the copy cannot see
//! anything in it that we did not. Only elements and attributes of known
//! namespaces are kept, and of these what the [`Rules`] allow.
//!
//! Refused: another encoding than UTF-8, a document type, entities, a tag that
//! is not closed. Comments and processing instructions are left out.

use std::{borrow::Cow, collections::HashSet};

use quick_xml::{
    XmlVersion,
    events::{BytesStart, Event},
    name::{QName, ResolveResult},
    reader::NsReader,
};

use super::zip::{Budget, Refused, Unpacked};

const MAX_DEPTH: usize = 512;
const MAX_ATTRIBUTES: usize = 512;
const MAX_NAMESPACES: usize = 256;
/// The namespace of `xml:space` and `xml:lang`.
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// An attribute with its value as it is meant, without entities.
pub struct Attribute<'a> {
    /// As it is written, with the prefix.
    raw: &'a str,
    /// `""`: none.
    pub ns: &'static str,
    pub name: &'a str,
    pub value: Cow<'a, str>,
}

/// The namespaces at an element.
pub struct Scope<'a> {
    reader: &'a NsReader<Unpacked<'a>>,
    rules: &'a dyn Fn(&str) -> Option<&'static str>,
}

impl Scope<'_> {
    /// Whether `prefix` stands for a namespace that is kept.
    pub fn knows(&self, prefix: &str) -> bool {
        let name = format!("{prefix}:x");
        match self.reader.resolver().resolve_attribute(QName(&name)).0 {
            ResolveResult::Bound(ns) => (self.rules)(ns.into_inner()).is_some(),
            _ => false,
        }
    }
}

/// What is kept.
pub trait Rules {
    /// The name we use for a namespace that is kept.
    fn namespace(uri: &str) -> Option<&'static str>;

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
}

/// Copy what `rules` allow.
pub fn copy<R: Rules>(input: Unpacked, budget: &Budget, rules: &mut R) -> Result<Vec<u8>, Refused> {
    let mut reader = NsReader::from_reader(input);
    reader
        .resolver_mut()
        .set_max_namespace_bindings(MAX_NAMESPACES);
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    let mut buffer = Vec::new();
    let mut depth = 0;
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
        let inside = depth > 0;
        let kept = inside && skipped.is_none();
        match event {
            Event::Start(tag) => {
                if !inside && std::mem::replace(&mut begun, true) {
                    return Err(Refused::Broken);
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(Refused::TooMuch);
                }
                if skipped.is_none() && !element(&reader, &tag, depth, rules, &mut out, ">")? {
                    skipped = Some(depth);
                }
            }
            Event::Empty(tag) => {
                if !inside && std::mem::replace(&mut begun, true) {
                    return Err(Refused::Broken);
                }
                if skipped.is_none() {
                    element(&reader, &tag, depth + 1, rules, &mut out, "/>")?;
                }
            }
            Event::End(tag) => {
                if skipped.is_none() {
                    out.push_str("</");
                    out.push_str(tag.name().into_inner());
                    out.push('>');
                } else if skipped == Some(depth) {
                    skipped = None;
                }
                depth = depth.checked_sub(1).ok_or(Refused::Broken)?;
            }
            Event::Text(text) => {
                if kept {
                    escape(&text.xml10_content(), false, &mut out)?;
                } else if !inside && !text.trim().is_empty() {
                    return Err(Refused::Broken);
                }
            }
            Event::CData(text) if inside => {
                if kept {
                    escape(&text.xml10_content(), false, &mut out)?;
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
                    escape(c.encode_utf8(&mut [0; 4]), false, &mut out)?;
                }
            }
            Event::Decl(declaration) if first => {
                let utf8 = match declaration.encoding() {
                    None => true,
                    Some(Ok(name)) => name.eq_ignore_ascii_case("utf-8"),
                    Some(Err(_)) => false,
                };
                if !utf8 || !matches!(declaration.version(), Ok(v) if v == "1.0") {
                    return Err(Refused::Broken);
                }
            }
            Event::Comment(_) | Event::PI(_) => {}
            Event::Eof if begun && !inside => return Ok(out.into_bytes()),
            Event::DocType(_)
            | Event::Decl(_)
            | Event::CData(_)
            | Event::GeneralRef(_)
            | Event::Eof => return Err(Refused::Broken),
        }
        first = false;
    }
}

/// Write a tag, unless it is left out.
fn element<R: Rules>(
    reader: &NsReader<Unpacked>,
    tag: &BytesStart,
    depth: usize,
    rules: &mut R,
    out: &mut String,
    end: &str,
) -> Result<bool, Refused> {
    let known = |found: ResolveResult| match found {
        ResolveResult::Bound(ns) if ns.into_inner() == XML => Some(XML),
        ResolveResult::Bound(ns) => R::namespace(ns.into_inner()),
        ResolveResult::Unbound => Some(""),
        ResolveResult::Unknown(_) => None,
    };
    let (ns, name) = reader.resolver().resolve_element(tag.name());
    let ns = known(ns);
    let name = name.into_inner();
    if depth == 1 && !ns.is_some_and(|ns| rules.root(ns, name)) {
        return Err(Refused::Broken);
    }

    let mut declared = Vec::new();
    let mut attributes = Vec::new();
    let mut seen = HashSet::new();
    for attribute in tag.attributes().with_checks(false) {
        let attribute = attribute.map_err(|_| Refused::Broken)?;
        let raw = attribute.key.into_inner();
        if seen.len() == MAX_ATTRIBUTES {
            return Err(Refused::TooMuch);
        }
        if !seen.insert(raw) {
            return Err(Refused::Broken);
        }
        let value = attribute
            .normalized_value(XmlVersion::Explicit1_0)
            .map_err(|_| Refused::Broken)?;
        if attribute.key.as_namespace_binding().is_some() {
            if value.is_empty() || R::namespace(&value).is_some() {
                declared.push((raw, value));
            }
            continue;
        }
        let (ns, name) = reader.resolver().resolve_attribute(attribute.key);
        if let Some(ns) = known(ns)
            && plain(raw)
        {
            attributes.push(Attribute {
                raw,
                ns,
                name: name.into_inner(),
                value,
            });
        }
    }
    let Some(ns) = ns.filter(|_| plain(tag.name().into_inner())) else {
        return Ok(false);
    };
    let scope = Scope {
        reader,
        rules: &R::namespace,
    };
    if !rules.element(ns, name, &mut attributes, &scope)? {
        return Ok(false);
    }
    out.push('<');
    out.push_str(tag.name().into_inner());
    for (raw, value) in declared
        .iter()
        .filter(|(raw, _)| plain(raw))
        .map(|(raw, value)| (*raw, value))
        .chain(attributes.iter().map(|a| (a.raw, &a.value)))
    {
        out.push(' ');
        out.push_str(raw);
        out.push_str("=\"");
        escape(value, true, out)?;
        out.push('"');
    }
    out.push_str(end);
    Ok(true)
}

/// A name as the formats we know have them, with a prefix or without.
pub fn plain(name: &str) -> bool {
    let part = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match name.split_once(':') {
        Some((prefix, name)) => part(prefix) && part(name),
        None => part(name),
    }
}

/// Write `text` so that every reader gets exactly this.
fn escape(text: &str, attribute: bool, out: &mut String) -> Result<(), Refused> {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' if attribute => out.push_str("&#10;"),
            '\t' if attribute => out.push_str("&#9;"),
            '\n' | '\t' => out.push(c),
            // Characters that XML does not have.
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => return Err(Refused::Broken),
            c => out.push(c),
        }
    }
    Ok(())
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
        fn namespace(uri: &str) -> Option<&'static str> {
            (uri == "k").then_some("known")
        }

        fn root(&self, ns: &str, name: &str) -> bool {
            (ns, name) == ("known", "root")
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

    fn copied(xml: &[u8]) -> Result<String, Refused> {
        let mut zip = Writer::new(1 << 26);
        zip.add("a", xml).unwrap();
        let zip = zip.finish().unwrap();
        let budget = Budget::new();
        let member = Archive::new(&zip).unwrap().open("a", &budget).unwrap();
        let out = String::from_utf8(copy(member, &budget, &mut Known)?).unwrap();
        Ok(out.split_once("?>\n").unwrap().1.to_owned())
    }

    #[test]
    fn only_what_is_known_is_kept() {
        for (xml, expected) in [
            ("<root xmlns='k'/>", "<root xmlns=\"k\"/>"),
            (
                "\u{feff}<?xml version='1.0' encoding='utf-8'?>\n<!-- a --><a:root xmlns:a='k' xmlns:b='u'><?p?><b:x>1<a:y/></b:x><a:y b:c='1' c='2' at='3'>4</a:y><a:bad>5<a:bad/></a:bad>6</a:root>\n",
                "<a:root xmlns:a=\"k\"><a:y c=\"2\">4</a:y>6</a:root>",
            ),
            // Not known: no namespace, and one that is taken away again.
            (
                "<a:root xmlns:a='k'><x/><a:y xmlns:a='u'><a:y/></a:y><a:z/></a:root>",
                "<a:root xmlns:a=\"k\"><a:z/></a:root>",
            ),
            // Everything that could be read in two ways is written in one.
            (
                "<root xmlns='k' q=\"'&quot;&#60;&#9;\t>\"><![CDATA[<bad>&amp;]]>&lt;&#x26;&gt;\r\n&#13;</root>",
                "<root xmlns=\"k\" q=\"'&quot;&lt;&#9; &gt;\">&lt;bad&gt;&amp;amp;&lt;&amp;&gt;\n&#13;</root>",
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
            ("<root xmlns='k'>&#1;</root>".into(), Refused::Broken),
            ("<root xmlns='k'><a></b></root>".into(), Refused::Broken),
            ("<root xmlns='k'><a>".into(), Refused::Broken),
            ("<root xmlns='k'/><root xmlns='k'/>".into(), Refused::Broken),
            ("<root xmlns='k'/>x".into(), Refused::Broken),
            ("<other xmlns='k'/>".into(), Refused::Broken),
            ("<root/>".into(), Refused::Broken),
            (String::new(), Refused::Broken),
            (deep(MAX_DEPTH), Refused::TooMuch),
            (format!("<root xmlns='k'{many}/>"), Refused::TooMuch),
            (format!("<root xmlns='k'{bindings}/>"), Refused::Broken),
            (
                format!("<root xmlns='k'>{}</root>", "a".repeat(9 << 20)),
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
