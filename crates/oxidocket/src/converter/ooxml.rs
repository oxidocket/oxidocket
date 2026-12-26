// SPDX-License-Identifier: MPL-2.0

//! Word and `PowerPoint` files, made again from the parts we know.
//!
//! A package is a set of parts that name each other in lists of relations. We
//! start at the root and follow the relations of the kinds in [`KINDS`]. Each
//! part gets a name and a content type from us, and must be what its relation
//! says. Nothing else gets into the new package: no workbook, embedded object,
//! macro, control, font or custom data, and no address outside.
//!
//! In a part, only certain elements may name another part, and only one of the
//! right kind ([`target`]). So nothing that expects an embedded file finds one,
//! not even a picture that is something else as well.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use super::{
    document::Rebuilt,
    image,
    xml::{self, Attribute, Namespace, Nowhere, Rules, Scope},
    zip::{Archive, Budget, Refused, Writer},
};

const W: &str = "w";
const P: &str = "p";
const A: &str = "a";
const C: &str = "c";
const DGM: &str = "dgm";
const DSP: &str = "dsp";
const V: &str = "v";
const O: &str = "o";
const R: &str = "r";
const MC: &str = "mc";
const CP: &str = "cp";
const EP: &str = "ep";
const CUSTOM: &str = "cust";
const VT: &str = "vt";
const XSI: &str = "xsi";
const RELS: &str = "rels";

/// The usual prefixes: some programs go by them, not by the namespace.
#[rustfmt::skip] // one per line
const NAMESPACES: &[Namespace] = &[
    (W, &["http://schemas.openxmlformats.org/wordprocessingml/2006/main", "http://purl.oclc.org/ooxml/wordprocessingml/main"]),
    (P, &["http://schemas.openxmlformats.org/presentationml/2006/main", "http://purl.oclc.org/ooxml/presentationml/main"]),
    (A, &["http://schemas.openxmlformats.org/drawingml/2006/main", "http://purl.oclc.org/ooxml/drawingml/main"]),
    (C, &["http://schemas.openxmlformats.org/drawingml/2006/chart", "http://purl.oclc.org/ooxml/drawingml/chart"]),
    (DGM, &["http://schemas.openxmlformats.org/drawingml/2006/diagram", "http://purl.oclc.org/ooxml/drawingml/diagram"]),
    (DSP, &["http://schemas.microsoft.com/office/drawing/2008/diagram"]),
    (V, &["urn:schemas-microsoft-com:vml"]),
    (O, &["urn:schemas-microsoft-com:office:office"]),
    (R, &["http://schemas.openxmlformats.org/officeDocument/2006/relationships", "http://purl.oclc.org/ooxml/officeDocument/relationships"]),
    (MC, &["http://schemas.openxmlformats.org/markup-compatibility/2006"]),
    (CP, &["http://schemas.openxmlformats.org/package/2006/metadata/core-properties"]),
    (EP, &["http://schemas.openxmlformats.org/officeDocument/2006/extended-properties", "http://purl.oclc.org/ooxml/officeDocument/extendedProperties"]),
    (CUSTOM, &["http://schemas.openxmlformats.org/officeDocument/2006/custom-properties", "http://purl.oclc.org/ooxml/officeDocument/customProperties"]),
    (VT, &["http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes", "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes"]),
    (XSI, &["http://www.w3.org/2001/XMLSchema-instance"]),
    ("dc", &["http://purl.org/dc/elements/1.1/"]),
    ("dcterms", &["http://purl.org/dc/terms/"]),
    ("m", &["http://schemas.openxmlformats.org/officeDocument/2006/math", "http://purl.oclc.org/ooxml/officeDocument/math"]),
    ("wp", &["http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing", "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"]),
    ("pic", &["http://schemas.openxmlformats.org/drawingml/2006/picture", "http://purl.oclc.org/ooxml/drawingml/picture"]),
    ("lc", &["http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas", "http://purl.oclc.org/ooxml/drawingml/lockedCanvas"]),
    ("cdr", &["http://schemas.openxmlformats.org/drawingml/2006/chartDrawing", "http://purl.oclc.org/ooxml/drawingml/chartDrawing"]),
    ("w10", &["urn:schemas-microsoft-com:office:word"]),
    ("w14", &["http://schemas.microsoft.com/office/word/2010/wordml"]),
    ("w15", &["http://schemas.microsoft.com/office/word/2012/wordml"]),
    ("wps", &["http://schemas.microsoft.com/office/word/2010/wordprocessingShape"]),
    ("wpg", &["http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"]),
    ("wpc", &["http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas"]),
    ("wp14", &["http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing"]),
    ("a14", &["http://schemas.microsoft.com/office/drawing/2010/main"]),
    ("c14", &["http://schemas.microsoft.com/office/drawing/2007/8/2/chart"]),
    ("p14", &["http://schemas.microsoft.com/office/powerpoint/2010/main"]),
];

/// A kind of part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Document,
    Presentation,
    Core,
    App,
    Custom,
    Styles,
    Numbering,
    Settings,
    Fonts,
    Header,
    Footer,
    Footnotes,
    Endnotes,
    Comments,
    Theme,
    ThemeOverride,
    Slide,
    Layout,
    Master,
    TableStyles,
    Chart,
    ChartShapes,
    DiagramData,
    DiagramLayout,
    DiagramStyle,
    DiagramColors,
    DiagramDrawing,
    Vml,
    Image,
}

struct Known {
    kind: Kind,
    /// The type of the relations to it, without the beginning.
    relation: &'static str,
    /// The first element.
    root: (&'static str, &'static str),
    /// The name in the new package, without a number and an extension.
    name: &'static str,
    content_type: &'static str,
}

const fn known(
    kind: Kind,
    relation: &'static str,
    root: (&'static str, &'static str),
    name: &'static str,
    content_type: &'static str,
) -> Known {
    Known {
        kind,
        relation,
        root,
        name,
        content_type,
    }
}

#[rustfmt::skip] // one per line
const KINDS: &[Known] = &[
    // The main part: which one it is, the caller says.
    known(Kind::Document, "officeDocument", (W, "document"), "word/document", "wordprocessingml.document.main+xml"),
    known(Kind::Presentation, "officeDocument", (P, "presentation"), "ppt/presentation", "presentationml.presentation.main+xml"),
    known(Kind::App, "extended-properties", (EP, "Properties"), "docProps/app", "extended-properties+xml"),
    known(Kind::Custom, "custom-properties", (CUSTOM, "Properties"), "docProps/custom", "custom-properties+xml"),
    known(Kind::Styles, "styles", (W, "styles"), "word/styles", "wordprocessingml.styles+xml"),
    known(Kind::Numbering, "numbering", (W, "numbering"), "word/numbering", "wordprocessingml.numbering+xml"),
    known(Kind::Settings, "settings", (W, "settings"), "word/settings", "wordprocessingml.settings+xml"),
    known(Kind::Fonts, "fontTable", (W, "fonts"), "word/fontTable", "wordprocessingml.fontTable+xml"),
    known(Kind::Header, "header", (W, "hdr"), "word/header", "wordprocessingml.header+xml"),
    known(Kind::Footer, "footer", (W, "ftr"), "word/footer", "wordprocessingml.footer+xml"),
    known(Kind::Footnotes, "footnotes", (W, "footnotes"), "word/footnotes", "wordprocessingml.footnotes+xml"),
    known(Kind::Endnotes, "endnotes", (W, "endnotes"), "word/endnotes", "wordprocessingml.endnotes+xml"),
    known(Kind::Comments, "comments", (W, "comments"), "word/comments", "wordprocessingml.comments+xml"),
    known(Kind::Theme, "theme", (A, "theme"), "theme/theme", "theme+xml"),
    known(Kind::ThemeOverride, "themeOverride", (A, "themeOverride"), "theme/themeOverride", "themeOverride+xml"),
    known(Kind::Slide, "slide", (P, "sld"), "ppt/slides/slide", "presentationml.slide+xml"),
    known(Kind::Layout, "slideLayout", (P, "sldLayout"), "ppt/slideLayouts/slideLayout", "presentationml.slideLayout+xml"),
    known(Kind::Master, "slideMaster", (P, "sldMaster"), "ppt/slideMasters/slideMaster", "presentationml.slideMaster+xml"),
    known(Kind::TableStyles, "tableStyles", (A, "tblStyleLst"), "ppt/tableStyles", "presentationml.tableStyles+xml"),
    known(Kind::Chart, "chart", (C, "chartSpace"), "charts/chart", "drawingml.chart+xml"),
    known(Kind::ChartShapes, "chartUserShapes", (C, "userShapes"), "drawings/drawing", "drawingml.chartshapes+xml"),
    known(Kind::DiagramData, "diagramData", (DGM, "dataModel"), "diagrams/data", "drawingml.diagramData+xml"),
    known(Kind::DiagramLayout, "diagramLayout", (DGM, "layoutDef"), "diagrams/layout", "drawingml.diagramLayout+xml"),
    known(Kind::DiagramStyle, "diagramQuickStyle", (DGM, "styleDef"), "diagrams/quickStyle", "drawingml.diagramStyle+xml"),
    known(Kind::DiagramColors, "diagramColors", (DGM, "colorsDef"), "diagrams/colors", "drawingml.diagramColors+xml"),
    known(Kind::DiagramDrawing, DIAGRAM_DRAWING, (DSP, "drawing"), "diagrams/drawing", "application/vnd.ms-office.drawingml.diagramDrawing+xml"),
    known(Kind::Core, CORE, (CP, "coreProperties"), "docProps/core", "application/vnd.openxmlformats-package.core-properties+xml"),
    // The only one without a namespace.
    known(Kind::Vml, "vmlDrawing", ("", "xml"), "drawings/vmlDrawing", "application/vnd.openxmlformats-officedocument.vmlDrawing"),
    known(Kind::Image, "image", ("", ""), "media/image", ""),
];

const RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const DIAGRAM_DRAWING: &str =
    "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
const CORE: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";

impl Known {
    fn relation_type(&self) -> String {
        if self.relation.contains(':') {
            self.relation.to_owned()
        } else {
            format!("{RELATION}{}", self.relation)
        }
    }

    fn content_type(&self) -> String {
        if self.content_type.contains('/') {
            self.content_type.to_owned()
        } else {
            format!(
                "application/vnd.openxmlformats-officedocument.{}",
                self.content_type
            )
        }
    }
}

/// Only the root may name these.
const AT_ROOT: [Kind; 5] = [
    Kind::Document,
    Kind::Presentation,
    Kind::Core,
    Kind::App,
    Kind::Custom,
];

/// The kind of part that `attribute` of an element may name.
fn target(ns: &str, element: &str, attribute: &str) -> Option<Kind> {
    Some(match (ns, element, attribute) {
        (A, "blip", "embed") | (V, "imagedata" | "fill" | "stroke", "id" | "relid" | "pict") => {
            Kind::Image
        }
        (C, "chart", "id") => Kind::Chart,
        (C, "userShapes", "id") => Kind::ChartShapes,
        (DGM, "relIds", "dm") => Kind::DiagramData,
        (DGM, "relIds", "lo") => Kind::DiagramLayout,
        (DGM, "relIds", "qs") => Kind::DiagramStyle,
        (DGM, "relIds", "cs") => Kind::DiagramColors,
        (W, "headerReference", "id") => Kind::Header,
        (W, "footerReference", "id") => Kind::Footer,
        (P, "sldId", "id") => Kind::Slide,
        (P, "sldMasterId", "id") => Kind::Master,
        (P, "sldLayoutId", "id") => Kind::Layout,
        (P, "legacyDrawing", "id") => Kind::Vml,
        _ => return None,
    })
}

/// Elements that are kept without what they name: readers see their content,
/// or their picture. Others that name something unknown are left out.
fn keeps_without_target(ns: &str, element: &str) -> bool {
    matches!(
        (ns, element),
        (W, "hyperlink")
            | (A, "hlinkClick" | "blip")
            | (P, "oleObj")
            | (V, "imagedata" | "fill" | "stroke")
    )
}

/// The relations of a part that are kept: by id, the kind and the new name.
type Relations = HashMap<String, (Kind, String)>;

struct Part<'a> {
    kind: Kind,
    relations: &'a Relations,
    /// Whether something was left out that readers would see.
    incomplete: bool,
}

/// Whether readers miss an element that is left out because of what it names.
/// Pictures are looked at by themselves: there can be a second one.
fn is_seen(ns: &str, element: &str) -> bool {
    matches!(
        (ns, element),
        (C, "chart")
            | (DGM, "relIds")
            | (P, "control" | "contentPart" | "sldId")
            | (
                W,
                "altChunk" | "subDoc" | "contentPart" | "headerReference" | "footerReference"
            )
    )
}

/// Whether a namespace is one of the chart types since Office 2016.
fn is_new_chart(uri: &str) -> bool {
    uri.contains("/chartex")
}

impl Rules for Part<'_> {
    const NAMESPACES: &'static [Namespace] = NAMESPACES;

    fn root(&self, ns: &str, name: &str) -> bool {
        find(self.kind).root == (ns, name)
    }

    fn element(
        &mut self,
        ns: &str,
        name: &str,
        attributes: &mut Vec<Attribute>,
        scope: &Scope,
    ) -> Result<bool, Refused> {
        match ns {
            "" if self.kind != Kind::Vml || name != "xml" => return Ok(false),
            O if name == "OLEObject" => return Ok(false),
            VT if !matches!(
                name,
                "lpwstr"
                    | "lpstr"
                    | "bstr"
                    | "i1"
                    | "i2"
                    | "i4"
                    | "i8"
                    | "int"
                    | "ui1"
                    | "ui2"
                    | "ui4"
                    | "ui8"
                    | "uint"
                    | "r4"
                    | "r8"
                    | "decimal"
                    | "bool"
                    | "date"
                    | "filetime"
                    | "vector"
                    | "variant"
            ) =>
            {
                return Ok(false);
            }
            // It is for programs that know a namespace that we leave out. They
            // take the other choice.
            MC if name == "Choice" => {
                let needs = attributes
                    .iter()
                    .find(|a| a.name == "Requires")
                    .map_or("", |a| &*a.value);
                let ours: Option<Vec<_>> =
                    needs.split_whitespace().map(|p| scope.prefix(p)).collect();
                let Some(ours) = ours.filter(|ours| !ours.is_empty()) else {
                    // The other choice for these charts is a text that says so.
                    self.incomplete |= needs
                        .split_whitespace()
                        .filter_map(|p| scope.uri(p))
                        .any(|uri| is_new_chart(&uri));
                    return Ok(false);
                };
                let ours = ours.join(" ");
                attributes.clear();
                attributes.push(Attribute {
                    ns: "",
                    name: "Requires",
                    value: ours.into(),
                });
            }
            // Such a chart without another choice.
            A if name == "graphicData" => {
                self.incomplete |= attributes.iter().any(|a| is_new_chart(&a.value));
            }
            _ => {}
        }
        let mut lost = false;
        let mut found = false;
        attributes.retain_mut(|a| match a.ns {
            MC => {
                // Names prefixes: ours, now.
                let known: Vec<_> = a
                    .value
                    .split_whitespace()
                    .filter_map(|p| scope.prefix(p))
                    .collect();
                a.value = known.join(" ").into();
                a.name == "Ignorable" && !a.value.is_empty()
            }
            // It names nothing: so do many shapes in the layout of a diagram.
            R if a.value.is_empty() => false,
            R => {
                let kind = target(ns, name, a.name);
                let there = self.relations.get(&*a.value).map(|(kind, _)| *kind);
                let keep = kind.is_some() && kind == there;
                lost |= !keep;
                found |= keep;
                keep
            }
            O if a.name == "relid" => {
                let there = self.relations.get(&*a.value).map(|(kind, _)| *kind);
                let keep = there.is_some() && there == target(ns, name, "relid");
                found |= keep;
                keep
            }
            // The type of a value: a name with a prefix.
            XSI => {
                let ours = a
                    .value
                    .split_once(':')
                    .and_then(|(prefix, name)| Some(format!("{}:{name}", scope.prefix(prefix)?)));
                a.name == "type" && ours.map(|ours| a.value = ours.into()).is_some()
            }
            // A drawing as a package of its own; addresses.
            O => !matches!(a.name, "gfxdata" | "href" | "althref"),
            "" if ns == V => !matches!(a.name, "src" | "href"),
            _ => true,
        });
        // Many themes name pictures that the file does not have.
        let picture =
            self.kind != Kind::Theme && matches!((ns, name), (A, "blip") | (V, "imagedata"));
        self.incomplete |= lost && (is_seen(ns, name) || picture && !found);
        Ok(!lost || keeps_without_target(ns, name))
    }

    fn address(&self, ns: &str, a: &Attribute) -> bool {
        match (a.ns, a.name) {
            (R, _) | (O, "relid") => self.relations.contains_key(&*a.value),
            (O, "href" | "althref" | "gfxdata") => false,
            ("", "src" | "href") => ns != V,
            _ => true,
        }
    }
}

/// Collects the relations of a part.
struct Reader<'a> {
    budget: &'a Budget,
    /// Of each the id, the type and the target.
    found: Vec<(String, String, String)>,
}

impl Rules for Reader<'_> {
    const NAMESPACES: &'static [Namespace] = &[(
        RELS,
        &["http://schemas.openxmlformats.org/package/2006/relationships"],
    )];

    fn root(&self, ns: &str, name: &str) -> bool {
        (ns, name) == (RELS, "Relationships")
    }

    fn element(
        &mut self,
        ns: &str,
        name: &str,
        attributes: &mut Vec<Attribute>,
        _: &Scope,
    ) -> Result<bool, Refused> {
        if (ns, name) == (RELS, "Relationship") {
            let get = |name: &str| {
                attributes
                    .iter()
                    .find(|a| a.ns.is_empty() && a.name == name)
                    .map(|a| &*a.value)
            };
            if get("TargetMode").is_none_or(|mode| mode == "Internal")
                && let (Some(id), Some(kind), Some(target)) =
                    (get("Id"), get("Type"), get("Target"))
                && xml::plain(id)
            {
                self.budget.keep(id.len() + kind.len() + target.len())?;
                self.found.push((id.into(), kind.into(), target.into()));
            }
        }
        Ok(true)
    }

    /// Nothing of it is written.
    fn address(&self, _: &str, _: &Attribute) -> bool {
        true
    }
}

fn find(kind: Kind) -> &'static Known {
    KINDS
        .iter()
        .find(|known| known.kind == kind)
        .expect("every kind is in the table")
}

/// The member that `target` names in a part in `dir`.
fn resolve(dir: &str, target: &str) -> String {
    let target = super::percent_decoded(target);
    let mut path: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for step in target.split('/') {
        match step {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            step => path.push(step),
        }
    }
    path.retain(|step| !step.is_empty());
    path.join("/")
}

struct Package<'a> {
    archive: &'a Archive<'a>,
    budget: &'a Budget,
    out: Writer<'a>,
    incomplete: bool,
    /// By member: what it is in the new package.
    parts: HashMap<String, (Kind, String)>,
    /// Members that are still to be copied.
    waiting: Vec<String>,
    /// How many there are of each kind.
    counts: HashMap<Kind, usize>,
    /// The parts that are in the new package, with their content types.
    types: BTreeMap<String, String>,
    /// The relations of each.
    lists: Vec<(String, Relations)>,
}

impl Package<'_> {
    /// The relations in the list `member`, for a part in `dir`, that are kept.
    /// What they name is given a place in the new package.
    fn relations(
        &mut self,
        member: &str,
        dir: &str,
        main: Option<Kind>,
    ) -> Result<Relations, Refused> {
        let mut kept = Relations::new();
        if !self.archive.has(member) {
            return Ok(kept);
        }
        let input = self
            .archive
            .open(member, self.budget)
            .ok_or(Refused::Broken)?;
        let mut reader = Reader {
            budget: self.budget,
            found: Vec::new(),
        };
        xml::copy(input, self.budget, &mut reader, &mut Nowhere)?;
        for (id, relation, target) in reader.found {
            let short = relation
                .strip_prefix(RELATION)
                .or_else(|| relation.strip_prefix(STRICT))
                .unwrap_or(&relation);
            // Strict files spell some in another way.
            let short = match short {
                "extendedProperties" => "extended-properties",
                "customProperties" => "custom-properties",
                other => other,
            };
            let Some(known) = KINDS.iter().find(|known| {
                known.relation == short
                    && if known.relation == "officeDocument" {
                        main == Some(known.kind)
                    } else {
                        main.is_some() == AT_ROOT.contains(&known.kind)
                    }
            }) else {
                continue;
            };
            let member = resolve(dir, &target).to_lowercase();
            if let Some(place) = self.place(&member, known)? {
                kept.insert(id, place);
            }
        }
        Ok(kept)
    }

    /// The kind and new name of a member, unless it is another kind, or is not
    /// there. Pictures are copied at once.
    fn place(&mut self, member: &str, known: &Known) -> Result<Option<(Kind, String)>, Refused> {
        if let Some(place) = self.parts.get(member) {
            return Ok((place.0 == known.kind).then(|| place.clone()));
        }
        let Some(input) = self.archive.open(member, self.budget) else {
            return Ok(None);
        };
        let (extension, picture) = match known.kind {
            Kind::Image => {
                let start = match input.start(image::BYTES) {
                    Err(Refused::Broken) => return Ok(None),
                    start => start?,
                };
                let Some((extension, media_type)) = image::kind(&start) else {
                    return Ok(None);
                };
                (extension, Some(media_type))
            }
            Kind::Vml => ("vml", None),
            _ => ("xml", None),
        };
        let count = self.counts.get(&known.kind).map_or(1, |count| count + 1);
        let number = if count == 1 {
            String::new()
        } else {
            count.to_string()
        };
        let name = format!("{}{number}.{extension}", known.name);
        if let Some(media_type) = picture {
            let Some(input) = self.archive.open(member, self.budget) else {
                return Ok(None);
            };
            match self.out.member(&name, |out| input.copy(out)) {
                Err(Refused::Broken) => return Ok(None),
                copied => copied?,
            }
            self.types.insert(name.clone(), media_type.to_owned());
        } else {
            self.waiting.push(member.to_owned());
        }
        self.counts.insert(known.kind, count);
        let place = (known.kind, name);
        self.parts.insert(member.to_owned(), place.clone());
        Ok(Some(place))
    }

    /// Copy the part `member` with its relations. Whether it is what it should
    /// be: if not, it is left out.
    fn part(&mut self, member: &str) -> Result<bool, Refused> {
        let (kind, name) = self.parts[member].clone();
        let (dir, file) = member.rsplit_once('/').unwrap_or(("", member));
        let copied = self
            .relations(&format!("{dir}/_rels/{file}.rels"), dir, None)
            .and_then(|relations| {
                let input = self
                    .archive
                    .open(member, self.budget)
                    .ok_or(Refused::Broken)?;
                let mut rules = Part {
                    kind,
                    relations: &relations,
                    incomplete: false,
                };
                self.out
                    .member(&name, |out| xml::copy(input, self.budget, &mut rules, out))?;
                self.incomplete |= rules.incomplete;
                Ok(relations)
            });
        let relations = match copied {
            Err(Refused::Broken) => {
                // A preview shows neither properties nor comments, and those of
                // PowerPoint are another format.
                self.incomplete |=
                    !matches!(kind, Kind::Core | Kind::App | Kind::Custom | Kind::Comments);
                return Ok(false);
            }
            other => other?,
        };
        self.types.insert(name.clone(), find(kind).content_type());
        self.lists.push((name, relations));
        Ok(true)
    }
}

/// The list of relations as we write it, with the targets from the root.
fn relation_list(relations: &Relations) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (id, (kind, name)) in relations {
        let relation = find(*kind).relation_type();
        out.push_str("<Relationship Id=\"");
        // It has letters, digits and a few signs: see `Reader`.
        out.push_str(id);
        let _ = write!(out, "\" Type=\"{relation}\" Target=\"/{name}\"/>");
    }
    out.push_str("</Relationships>");
    out
}

/// The document made again, at most `most` bytes. `presentation`: what it must
/// be; otherwise a text.
pub fn rebuild(
    archive: &Archive,
    budget: &Budget,
    presentation: bool,
    most: usize,
) -> Result<Rebuilt, Refused> {
    let main = if presentation {
        Kind::Presentation
    } else {
        Kind::Document
    };
    let mut package = Package {
        archive,
        budget,
        out: Writer::new(most, budget),
        incomplete: false,
        parts: HashMap::new(),
        waiting: Vec::new(),
        counts: HashMap::new(),
        types: BTreeMap::new(),
        lists: Vec::new(),
    };
    let root = package.relations("_rels/.rels", "", Some(main))?;
    if !root.values().any(|(kind, _)| *kind == main) {
        return Err(Refused::Broken);
    }
    while let Some(member) = package.waiting.pop() {
        if !package.part(&member)? && package.parts[&member].0 == main {
            return Err(Refused::Broken);
        }
    }
    package.lists.push((String::new(), root));
    for (name, mut relations) in package.lists {
        relations.retain(|_, (_, target)| package.types.contains_key(target));
        if !relations.is_empty() {
            let (dir, file) = name.rsplit_once('/').unwrap_or(("", &name));
            let name = format!("{dir}/_rels/{file}.rels");
            let list = relation_list(&relations);
            package.out.add(name.trim_start_matches('/'), &list)?;
        }
    }
    let mut types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    );
    for (name, content_type) in &package.types {
        let _ = write!(
            types,
            "<Override PartName=\"/{name}\" ContentType=\"{content_type}\"/>"
        );
    }
    types.push_str("</Types>");
    package.out.add("[Content_Types].xml", &types)?;
    Ok(Rebuilt {
        bytes: package.out.finish()?,
        incomplete: package.incomplete,
    })
}
