// SPDX-License-Identifier: MPL-2.0

//! `OpenDocument` texts and presentations, made again from the parts we know:
//! the content, styles, settings, metadata and pictures.
//!
//! Such a file refers to its parts with `xlink:href`, and could load anything
//! with it. So it is kept only on elements that show a picture, and only for a
//! picture that we copied. Objects, charts and formulas are files of their own
//! inside the document. They are left out, and readers see the picture that
//! programs store next to each. Documents within an element, forms, scripts,
//! and data that comes from elsewhere are not in the lists below.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use super::{
    document::Rebuilt,
    image,
    xml::{self, Attribute, Namespace, Rules, Scope},
    zip::{Archive, Budget, Refused, Writer},
};

const OFFICE: &str = "office";
const DRAW: &str = "draw";
const STYLE: &str = "style";
const TEXT: &str = "text";
const PRESENTATION: &str = "presentation";
const CONFIG: &str = "config";
const LOEXT: &str = "loext";
const XLINK: &str = "xlink";

/// The usual prefixes. Formulas begin with one, and keep it.
#[rustfmt::skip] // one per line
const NAMESPACES: &[Namespace] = &[
    (OFFICE, &["urn:oasis:names:tc:opendocument:xmlns:office:1.0"]),
    (DRAW, &["urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"]),
    (STYLE, &["urn:oasis:names:tc:opendocument:xmlns:style:1.0"]),
    (TEXT, &["urn:oasis:names:tc:opendocument:xmlns:text:1.0"]),
    (PRESENTATION, &["urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"]),
    (CONFIG, &["urn:oasis:names:tc:opendocument:xmlns:config:1.0"]),
    (LOEXT, &["urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"]),
    (XLINK, &["http://www.w3.org/1999/xlink"]),
    ("table", &["urn:oasis:names:tc:opendocument:xmlns:table:1.0"]),
    ("number", &["urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0"]),
    ("svg", &["urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"]),
    ("dr3d", &["urn:oasis:names:tc:opendocument:xmlns:dr3d:1.0"]),
    ("meta", &["urn:oasis:names:tc:opendocument:xmlns:meta:1.0"]),
    ("dc", &["http://purl.org/dc/elements/1.1/"]),
    ("field", &["urn:openoffice:names:experimental:ooo-ms-interop:xmlns:field:1.0"]),
    // Only attributes, and the beginnings of formulas.
    ("fo", &["urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"]),
    ("of", &["urn:oasis:names:tc:opendocument:xmlns:of:1.2"]),
    ("ooo", &["http://openoffice.org/2004/office"]),
    ("ooow", &["http://openoffice.org/2004/writer"]),
    ("oooc", &["http://openoffice.org/2004/calc"]),
    ("officeooo", &["http://openoffice.org/2009/office"]),
    ("drawooo", &["http://openoffice.org/2010/draw"]),
    ("tableooo", &["http://openoffice.org/2009/table"]),
    ("css3t", &["http://www.w3.org/TR/css3-text/"]),
];

/// The members besides the pictures, and their first elements.
const MEMBERS: [(&str, &str); 4] = [
    ("content.xml", "document-content"),
    ("styles.xml", "document-styles"),
    ("settings.xml", "document-settings"),
    ("meta.xml", "document-meta"),
];

/// The pictures of the document that go into the new one.
#[derive(Default)]
struct Pictures {
    /// By member: the new name, unless it is not a picture we know.
    names: HashMap<String, Option<String>>,
    /// The same for each new name, with its media type.
    kept: BTreeMap<String, (String, &'static str)>,
}

/// What a frame has: the picture of an object or another picture, one of which
/// programs show.
#[derive(Default)]
struct Frame {
    wants: bool,
    shows: bool,
}

struct Part<'a> {
    archive: &'a Archive<'a>,
    budget: &'a Budget,
    pictures: &'a mut Pictures,
    root: &'static str,
    /// Of the format, as the first element says.
    version: Option<String>,
    /// What may be in `office:body`.
    body: &'static str,
    frame: Frame,
    /// Whether something was left out that readers would see.
    incomplete: bool,
}

impl Part<'_> {
    /// Whether an element is one we know.
    fn keeps(&self, ns: &str, name: &str, attributes: &[Attribute]) -> bool {
        match ns {
            OFFICE => {
                name == self.root
                    || name == self.body
                    || matches!(
                        name,
                        "automatic-styles"
                            | "styles"
                            | "master-styles"
                            | "font-face-decls"
                            | "body"
                            | "settings"
                            | "meta"
                            | "annotation"
                            | "annotation-end"
                            | "change-info"
                    )
            }
            DRAW => matches!(
                name,
                "page"
                    | "frame"
                    | "image"
                    | "text-box"
                    | "rect"
                    | "line"
                    | "polyline"
                    | "polygon"
                    | "regular-polygon"
                    | "path"
                    | "circle"
                    | "ellipse"
                    | "g"
                    | "connector"
                    | "caption"
                    | "measure"
                    | "custom-shape"
                    | "enhanced-geometry"
                    | "equation"
                    | "handle"
                    | "glue-point"
                    | "page-thumbnail"
                    | "layer-set"
                    | "layer"
                    | "gradient"
                    | "hatch"
                    | "fill-image"
                    | "opacity"
                    | "marker"
                    | "stroke-dash"
                    | "a"
                    | "contour-polygon"
                    | "contour-path"
            ),
            LOEXT => matches!(
                name,
                "graphic-properties"
                    | "content-control"
                    | "gradient-stop"
                    | "opacity-stop"
                    | "theme"
                    | "theme-colors"
                    | "color"
                    | "complex-color"
                    | "transformation"
                    | "table"
                    | "table-column"
                    | "table-row"
                    | "table-cell"
                    | "covered-table-cell"
                    | "page-name"
            ),
            // The source of a program, which would be shown as text.
            TEXT => name != "script",
            PRESENTATION => !matches!(name, "sound" | "event-listener"),
            // Settings of a printer are bytes for its driver.
            CONFIG => attributes
                .iter()
                .find(|a| a.ns == CONFIG && a.name == "type")
                .is_none_or(|a| {
                    matches!(
                        &*a.value,
                        "boolean" | "short" | "int" | "long" | "double" | "string" | "datetime"
                    )
                }),
            STYLE | "table" | "number" | "svg" | "dr3d" | "meta" | "dc" | "field" => true,
            _ => false,
        }
    }

    /// The new name of the picture `href`.
    fn picture(&mut self, href: &str) -> Result<Option<String>, Refused> {
        let member = super::percent_decoded(href);
        let member = member.strip_prefix("./").unwrap_or(&member).to_lowercase();
        if let Some(name) = self.pictures.names.get(&member) {
            return Ok(name.clone());
        }
        let Some(input) = self.archive.open(&member, self.budget) else {
            return Ok(None);
        };
        let kind = match input.start(image::BYTES) {
            Err(Refused::Broken) => None,
            start => image::kind(&start?),
        };
        let name = kind.map(|(extension, media_type)| {
            let name = format!("Pictures/{}.{extension}", self.pictures.names.len() + 1);
            self.pictures
                .kept
                .insert(name.clone(), (member.clone(), media_type));
            name
        });
        self.pictures.names.insert(member, name.clone());
        Ok(name)
    }

    /// The end of a frame, or the beginning of the next.
    fn end_frame(&mut self) {
        let frame = std::mem::take(&mut self.frame);
        self.incomplete |= frame.wants && !frame.shows;
    }

    /// Notice what readers will miss if this element is left out, or what is
    /// shown instead.
    fn look(&mut self, ns: &str, name: &str) {
        match (ns, name) {
            (DRAW, "frame") => self.end_frame(),
            (DRAW, "image" | "object" | "object-ole" | "applet" | "plugin" | "floating-frame") => {
                self.frame.wants = true;
            }
            (DRAW, "control") => self.incomplete = true,
            _ => {}
        }
    }
}

impl Rules for Part<'_> {
    const NAMESPACES: &'static [Namespace] = NAMESPACES;

    fn root(&self, ns: &str, name: &str) -> bool {
        (ns, name) == (OFFICE, self.root)
    }

    fn element(
        &mut self,
        ns: &str,
        name: &str,
        attributes: &mut Vec<Attribute>,
        _: &Scope,
    ) -> Result<bool, Refused> {
        self.look(ns, name);
        if !self.keeps(ns, name, attributes) {
            return Ok(false);
        }
        if ns == OFFICE && name == self.root {
            self.version = attributes
                .iter()
                .find(|a| a.ns == OFFICE && a.name == "version")
                .map(|a| a.value.to_string())
                .filter(|v| v.len() < 8 && v.chars().all(|c| c.is_ascii_digit() || c == '.'));
        }
        attributes.retain(|a| {
            a.ns != OFFICE
                || matches!(
                    a.name,
                    "value-type"
                        | "value"
                        | "date-value"
                        | "time-value"
                        | "boolean-value"
                        | "string-value"
                        | "currency"
                        | "version"
                        | "mimetype"
                        | "name"
                        | "display"
                )
        });
        let Some(at) = attributes
            .iter()
            .position(|a| a.ns == XLINK && a.name == "href")
        else {
            return Ok(true);
        };
        let shows = matches!(
            (ns, name),
            (DRAW, "image" | "fill-image")
                | (STYLE, "background-image")
                | (TEXT, "list-level-style-image")
        );
        if shows {
            let picture = self.picture(&attributes[at].value)?;
            self.frame.shows |= name == "image" && picture.is_some();
            let Some(picture) = picture else {
                return Ok(false);
            };
            attributes[at].value = picture.into();
        } else if !attributes[at].value.starts_with('#') {
            attributes.remove(at);
        }
        Ok(true)
    }

    fn address(&self, _: &str, a: &Attribute) -> bool {
        (a.ns, a.name) != (XLINK, "href")
            || a.value.starts_with('#')
            || self.pictures.kept.contains_key(&*a.value)
    }
}

/// The document made again, at most `most` bytes. `presentation`: what it must
/// be; otherwise a text.
pub fn rebuild(
    archive: &Archive,
    budget: &Budget,
    presentation: bool,
    most: usize,
) -> Result<Rebuilt, Refused> {
    let body = if presentation { "presentation" } else { "text" };
    let media_type = format!("application/vnd.oasis.opendocument.{body}");
    let mimetype = archive
        .open("mimetype", budget)
        .ok_or(Refused::Broken)?
        .start(100)?;
    if mimetype != media_type.as_bytes() {
        return Err(Refused::Broken);
    }
    let mut out = Writer::new(most, budget);
    out.add_stored("mimetype", &media_type)?;
    let mut pictures = Pictures::default();
    let mut types = Vec::new();
    let mut version = None;
    let mut incomplete = false;
    for (member, root) in MEMBERS {
        let Some(input) = archive.open(member, budget) else {
            if member == "content.xml" {
                return Err(Refused::Broken);
            }
            continue;
        };
        let mut rules = Part {
            archive,
            budget,
            pictures: &mut pictures,
            root,
            version: None,
            body,
            frame: Frame::default(),
            incomplete: false,
        };
        out.member(member, |out| xml::copy(input, budget, &mut rules, out))?;
        rules.end_frame();
        incomplete |= rules.incomplete;
        if member == "content.xml" {
            version = rules.version;
        }
        types.push((member.to_owned(), "text/xml"));
    }
    for (name, (member, media_type)) in pictures.kept {
        let copied = archive
            .open(&member, budget)
            .ok_or(Refused::Broken)
            .and_then(|input| out.member(&name, |out| input.copy(out)));
        match copied {
            // A damaged picture. What names it names nothing now.
            Err(Refused::Broken) => incomplete = true,
            copied => {
                copied?;
                types.push((name, media_type));
            }
        }
    }
    // LibreOffice takes the file for damaged if this is not the same version.
    let version = version.map_or_else(String::new, |v| format!(" manifest:version=\"{v}\""));
    let mut manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"{version}><manifest:file-entry manifest:full-path=\"/\"{version} manifest:media-type=\"{media_type}\"/>"
    );
    for (name, media_type) in types {
        let media_type = media_type.replace('"', "&quot;");
        let _ = write!(
            manifest,
            "<manifest:file-entry manifest:full-path=\"{name}\" manifest:media-type=\"{media_type}\"/>"
        );
    }
    manifest.push_str("</manifest:manifest>");
    out.add("META-INF/manifest.xml", &manifest)?;
    Ok(Rebuilt {
        bytes: out.finish()?,
        incomplete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `element` takes other addresses away. This is what stops one that it
    /// missed.
    #[test]
    fn only_our_pictures_and_places_in_the_document_are_addresses() {
        let budget = Budget::new();
        let mut zip = Writer::new(1 << 20, &budget);
        zip.add("a", "").unwrap();
        let zip = zip.finish().unwrap();
        let archive = Archive::new(&zip).unwrap();
        let mut pictures = Pictures::default();
        pictures
            .kept
            .insert("Pictures/1.png".into(), ("a.png".into(), "image/png"));
        let part = Part {
            archive: &archive,
            budget: &budget,
            pictures: &mut pictures,
            root: "document-content",
            version: None,
            body: "text",
            frame: Frame::default(),
            incomplete: false,
        };
        for (ns, name, value, expected) in [
            (XLINK, "href", "Pictures/1.png", true),
            (XLINK, "href", "#here", true),
            (XLINK, "type", "simple", true),
            (XLINK, "href", "Pictures/2.png", false),
            (XLINK, "href", "a.png", false),
            (XLINK, "href", "file:///a.png", false),
            (XLINK, "href", "", false),
        ] {
            let attribute = Attribute {
                ns,
                name,
                value: value.into(),
            };
            assert_eq!(part.address(DRAW, &attribute), expected, "{name}={value}");
        }
    }
}
