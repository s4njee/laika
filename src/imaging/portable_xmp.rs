//! An XMP packet with edits to its top-level RDF properties. Keep the original XML of
//! unrelated attributes, nested properties and namespaces when updating a packet.

use roxmltree::{Document, Node};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::ops::Range;

use super::metadata_file;
pub use super::xmp_names::{NAMESPACES, laika};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const EMPTY: &str =
    "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"></rdf:RDF></x:xmpmeta>";

#[derive(Clone)]
enum Value {
    Text(String),
    Bag(Vec<String>),
    Seq(Vec<String>),
    Alt(Vec<(String, String)>),
    Structure(BTreeMap<String, String>),
    Other,
}

#[derive(Clone)]
struct Property {
    value: Value,
    ranges: Vec<Range<usize>>,
}

#[derive(Clone)]
pub struct Xmp {
    xml: String,
    rdf: Range<usize>,
    subject: String,
    properties: HashMap<String, Property>,
    edits: BTreeMap<String, Option<Value>>,
    blank: bool,
}

impl Xmp {
    pub fn new() -> Self {
        Self::parse(EMPTY.as_bytes()).expect("Laika's empty XMP is valid")
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > metadata_file::MAX_PACKET {
            return Err("XMP packet is too large".into());
        }
        let xml = match bytes {
            [0xFF, 0xFE, rest @ ..] if rest.len() % 2 == 0 => {
                String::from_utf16(&rest.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>())
                    .map_err(|e| e.to_string())?
            }
            [0xFE, 0xFF, rest @ ..] if rest.len() % 2 == 0 => {
                String::from_utf16(&rest.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect::<Vec<_>>())
                    .map_err(|e| e.to_string())?
            }
            _ => std::str::from_utf8(bytes).map_err(|e| e.to_string())?.to_owned(),
        };
        // Remove padding and the optional declaration, which may name the input's encoding.
        let xml = xml.trim_start_matches('\u{feff}').trim_end_matches('\0');
        let xml = xml
            .strip_prefix("<?xml ")
            .and_then(|s| s.split_once("?>").map(|(_, rest)| rest))
            .unwrap_or(xml)
            .to_owned();
        let doc = Document::parse(&xml).map_err(|e| format!("Invalid XMP packet. {e}"))?;
        let root = doc.root_element().range();
        let within_root = |range: Range<usize>| range.start - root.start..range.end - root.start;
        let rdf = doc
            .descendants()
            .find(|n| n.has_tag_name((RDF, "RDF")))
            .ok_or("No RDF in the XMP packet")?;
        let rdf_range = within_root(rdf.range());
        let descriptions = || rdf.children().filter(|n| n.has_tag_name((RDF, "Description")));
        let subject = descriptions()
            .map(|n| n.attribute((RDF, "about")).unwrap_or_default())
            .find(|subject| subject.is_empty())
            .or_else(|| descriptions().next().and_then(|n| n.attribute((RDF, "about"))))
            .unwrap_or_default()
            .to_owned();
        let mut properties: HashMap<String, Property> = HashMap::new();
        let mut add = |ns: Option<&str>, local: &str, value, range| {
            let Some((prefix, _)) = NAMESPACES.iter().find(|(_, uri)| Some(*uri) == ns) else {
                return;
            };
            properties
                .entry(format!("{prefix}:{local}"))
                .or_insert_with(|| Property { value, ranges: Vec::new() })
                .ranges
                .push(within_root(range));
        };
        for description in descriptions().filter(|n| n.attribute((RDF, "about")).unwrap_or_default() == subject) {
            for attr in description.attributes() {
                add(attr.namespace(), attr.name(), Value::Text(attr.value().to_owned()), attr.range());
            }
            for node in description.children().filter(Node::is_element) {
                let name = node.tag_name();
                add(name.namespace(), name.name(), property(node), node.range());
            }
        }
        Ok(Self {
            xml: xml[root].to_owned(),
            rdf: rdf_range,
            subject,
            properties,
            edits: BTreeMap::new(),
            blank: false,
        })
    }

    fn value(&self, path: &str) -> Option<&Value> {
        self.edits
            .get(path)
            .map_or_else(|| self.properties.get(path).map(|p| &p.value), Option::as_ref)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.value(path).is_some()
    }

    pub fn get(&self, path: &str) -> Option<String> {
        match self.value(path)? {
            Value::Text(value) => Some(value.clone()),
            Value::Alt(values) => values
                .iter()
                .find(|(lang, _)| lang == "x-default")
                .or(values.first())
                .map(|(_, value)| value.clone()),
            _ => None,
        }
    }

    pub fn list(&self, path: &str) -> Option<Vec<String>> {
        match self.value(path)? {
            Value::Bag(values) | Value::Seq(values) => Some(values.clone()),
            Value::Alt(values) => Some(values.iter().map(|(_, value)| value.clone()).collect()),
            _ => None,
        }
    }

    pub(crate) fn get_struct_text(&self, path: &str, field: &str) -> Option<String> {
        let (prefix, _) = path.split_once(':')?;
        let Value::Structure(members) = self.value(path)? else { return None };
        members.get(&format!("{prefix}:{field}")).cloned()
    }

    pub(crate) fn set_struct_text(&mut self, path: &str, field: &str, value: &str) {
        let Some((prefix, _)) = path.split_once(':') else { return };
        if !matches!(self.edits.get(path), Some(Some(Value::Structure(_)))) {
            let structure = match self.value(path) {
                Some(Value::Structure(members)) => members.clone(),
                _ => BTreeMap::new(),
            };
            self.edits.insert(path.into(), Some(Value::Structure(structure)));
        }
        if let Some(Some(Value::Structure(members))) = self.edits.get_mut(path) {
            members.insert(format!("{prefix}:{field}"), value.into());
        }
    }

    pub fn set(&mut self, path: &str, value: &str) {
        self.edits.insert(path.into(), Some(Value::Text(value.into())));
    }

    pub fn set_bag(&mut self, path: &str, values: &[String]) {
        self.edits.insert(path.into(), Some(Value::Bag(values.to_vec())));
    }

    pub fn set_seq(&mut self, path: &str, values: &[String]) {
        self.edits.insert(path.into(), Some(Value::Seq(values.to_vec())));
    }

    pub fn set_text(&mut self, path: &str, value: &str) {
        let mut values = match self.value(path) {
            Some(Value::Alt(values)) => values.clone(),
            _ => Vec::new(),
        };
        values.retain(|(lang, _)| lang != "x-default");
        values.insert(0, ("x-default".into(), value.into()));
        self.edits.insert(path.into(), Some(Value::Alt(values)));
    }

    pub fn clear_text(&mut self, path: &str) {
        if self.blank || matches!(self.value(path), Some(Value::Alt(values)) if values.iter().any(|(lang, _)| lang != "x-default")) {
            self.set_text(path, "");
        } else {
            self.remove(path);
        }
    }

    pub fn clear_value(&mut self, path: &str) {
        if self.blank {
            self.set(path, "");
        } else {
            self.remove(path);
        }
    }

    pub fn clear_bag(&mut self, path: &str) {
        if self.blank {
            self.set_bag(path, &[]);
        } else {
            self.remove(path);
        }
    }

    pub fn remove(&mut self, path: &str) {
        self.edits.insert(path.into(), None);
    }

    /// Writes an explicit empty field so older IPTC entries cannot supply the cleared value.
    pub(crate) fn keep_clear_values(&mut self) {
        self.blank = true;
    }

    pub fn serialize(&self) -> Vec<u8> {
        if self.edits.is_empty() {
            return self.xml.as_bytes().to_vec();
        }
        let mut tags = String::new();
        for (path, value) in &self.edits {
            let Some(value) = value else { continue };
            let Some((prefix, _)) = path.split_once(':') else { continue };
            if NAMESPACES.iter().any(|(known, _)| prefix == *known) {
                write_property(&mut tags, path, value);
            }
        }
        let mut changes: Vec<_> = self
            .edits
            .keys()
            .filter_map(|key| self.properties.get(key))
            .flat_map(|p| p.ranges.iter().cloned().map(|range| (range, String::new())))
            .collect();
        if !tags.is_empty() {
            let mut description = format!("<rdf:Description rdf:about=\"{}\"", escape(&self.subject));
            for (prefix, uri) in NAMESPACES.iter().chain(&[("rdf", RDF)]) {
                let _ = write!(description, " xmlns:{prefix}=\"{uri}\"");
            }
            description.push('>');
            description.push_str(&tags);
            description.push_str("</rdf:Description>");
            let rdf = &self.xml[self.rdf.clone()];
            if let Some(end) = rdf.rfind("</") {
                let at = self.rdf.start + end;
                changes.push((at..at, description));
            } else {
                let qualified = rdf[1..]
                    .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                    .next()
                    .unwrap_or("rdf:RDF");
                changes.push((self.rdf.end - 2..self.rdf.end, format!(">{description}</{qualified}>")));
            }
        }
        let mut xml = self.xml.clone();
        changes.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, replacement) in changes {
            xml.replace_range(range, &replacement);
        }
        xml.into_bytes()
    }
}

impl Default for Xmp {
    fn default() -> Self {
        Self::new()
    }
}

fn text(node: Node<'_, '_>) -> String {
    node.attribute((RDF, "resource"))
        .map(str::to_owned)
        .unwrap_or_else(|| node.children().filter(Node::is_text).filter_map(|n| n.text()).collect())
}

fn structure(node: Node<'_, '_>) -> Value {
    let mut members = BTreeMap::new();
    let mut add = |ns, name, value| {
        if let Some((prefix, _)) = NAMESPACES.iter().find(|(_, uri)| Some(*uri) == ns) {
            members.insert(format!("{prefix}:{name}"), value);
        }
    };
    for attr in node.attributes() {
        add(attr.namespace(), attr.name(), attr.value().to_owned());
    }
    for child in node.children().filter(Node::is_element) {
        if !child.children().any(|node| node.is_element()) {
            let name = child.tag_name();
            add(name.namespace(), name.name(), text(child));
        }
    }
    Value::Structure(members)
}

fn property(node: Node<'_, '_>) -> Value {
    if node.attribute((RDF, "parseType")) == Some("Resource")
        || node.has_tag_name(("http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/", "CreatorContactInfo"))
    {
        let container = node.children().find(|child| child.has_tag_name((RDF, "Description"))).unwrap_or(node);
        return structure(container);
    }
    let Some(child) = node.children().find(Node::is_element) else {
        return Value::Text(text(node));
    };
    let items = || {
        child
            .children()
            .filter(|n| n.has_tag_name((RDF, "li")) && !n.children().any(|x| x.is_element()))
    };
    match (child.tag_name().namespace(), child.tag_name().name()) {
        (Some(RDF), "Bag") => Value::Bag(items().map(text).collect()),
        (Some(RDF), "Seq") => Value::Seq(items().map(text).collect()),
        (Some(RDF), "Alt") => Value::Alt(
            items()
                .map(|n| (n.attribute((XML, "lang")).unwrap_or_default().to_owned(), text(n)))
                .collect(),
        ),
        (Some(RDF), "value") => Value::Text(text(child)),
        _ => Value::Other,
    }
}

fn escape(source: &str) -> String {
    source
        .chars()
        .filter(|c| matches!(c, '\t' | '\r' | '\n') || *c >= ' ' && !matches!(*c, '\u{fffe}' | '\u{ffff}'))
        .flat_map(|c| {
            let entity = match c {
                '&' => "&amp;",
                '<' => "&lt;",
                '>' => "&gt;",
                '"' => "&quot;",
                '\r' => "&#13;",
                _ => "",
            };
            let literal = entity.is_empty().then_some(c);
            literal.into_iter().chain(entity.chars())
        })
        .collect()
}

fn write_property(xml: &mut String, path: &str, value: &Value) {
    if matches!(value, Value::Structure(_)) {
        let _ = write!(xml, r#"<{path} rdf:parseType="Resource">"#);
    } else {
        let _ = write!(xml, "<{path}>");
    }
    match value {
        Value::Text(value) => xml.push_str(&escape(value)),
        Value::Bag(values) | Value::Seq(values) => {
            let container = if matches!(value, Value::Bag(_)) { "Bag" } else { "Seq" };
            let _ = write!(xml, "<rdf:{container}>");
            for value in values {
                let _ = write!(xml, "<rdf:li>{}</rdf:li>", escape(value));
            }
            let _ = write!(xml, "</rdf:{container}>");
        }
        Value::Alt(values) => {
            xml.push_str("<rdf:Alt>");
            for (lang, value) in values {
                let _ = write!(xml, "<rdf:li xml:lang=\"{}\">{}</rdf:li>", escape(lang), escape(value));
            }
            xml.push_str("</rdf:Alt>");
        }
        Value::Structure(members) => {
            for (field, value) in members {
                let _ = write!(xml, "<{field}>{}</{field}>", escape(value));
            }
        }
        Value::Other => {}
    }
    let _ = write!(xml, "</{path}>");
}

#[cfg(test)]
pub mod tests {
    pub const LIGHTROOM_SIDECAR: &str = include_str!("../../tests/fixtures/catalogs/lightroom-sidecar.xmp");

    #[test]
    fn edits_by_namespace_and_preserves_other_subjects_and_languages() {
        use super::Xmp;
        let packet = br#"<?xpacket begin=""?>
            <r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
                xmlns:rating="http://ns.adobe.com/xap/1.0/" xmlns:d="http://purl.org/dc/elements/1.1/">
                <r:Description r:about="" rating:Rating="2">
                    <d:title><r:Alt><r:li xml:lang="fr">Titre</r:li><r:li xml:lang="x-default">Default</r:li></r:Alt></d:title>
                </r:Description>
                <r:Description r:about="elsewhere" rating:Rating="5"/>
            </r:RDF><?xpacket end="w"?>"#;
        let mut doc = Xmp::parse(packet).unwrap();
        assert_eq!(doc.get("dc:title").as_deref(), Some("Default"));
        doc.set("xmp:Rating", "4");
        doc.clear_text("dc:title");
        let xml = String::from_utf8(doc.serialize()).unwrap();
        assert!(xml.contains("rating:Rating=\"5\"") && !xml.contains("xpacket"));
        let back = Xmp::parse(xml.as_bytes()).unwrap();
        assert_eq!(back.get("xmp:Rating").as_deref(), Some("4"));
        assert_eq!(back.get("dc:title").as_deref(), Some(""));
        assert_eq!(back.list("dc:title").unwrap(), ["", "Titre"]);
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn read_embedded(path: &std::path::Path) -> Result<Xmp, String> {
    let embedded = metadata_file::read(path)?;
    let mut doc = match embedded.xmp {
        Some(packet) => Xmp::parse(&packet)?,
        None => Xmp::new(),
    };
    if let Some(iim) = &embedded.iim {
        let mut fields = metadata_file::iim_fields(iim);
        let swapped;
        if fields.is_empty() && iim.len() % 4 == 0 {
            // TIFF also permits IIM stored as LONG values, word-swapped by some writers.
            swapped = iim.chunks_exact(4).flat_map(|word| word.iter().rev().copied()).collect::<Vec<_>>();
            fields = metadata_file::iim_fields(&swapped);
        }
        let values = |tag| fields.iter().filter(move |(record, dataset, _)| *record == 2 && *dataset == tag)
            .map(|(_, _, bytes)| metadata_file::iim_text(bytes));
        for &field in crate::photo_metadata::Field::ALL {
            if let Some(tag) = field.iim() {
                field.read_iim(&mut doc, values(tag));
            }
        }
        if !doc.contains("dc:subject") {
            let keywords = values(25).collect::<Vec<_>>();
            if !keywords.is_empty() {
                doc.set_bag("dc:subject", &keywords);
            }
        }
    }
    Ok(doc)
}
