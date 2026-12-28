//! The Library filter (L32): what the filter bar's Text, Attribute and Metadata modes ask of
//! a photo, the values and counts its metadata columns list, and saved filter presets.
//!
//! A mode's criteria only apply while the mode is on, as in Lightroom: switching Attribute off
//! keeps what was set there for when it comes back. Metadata columns narrow from left to
//! right: each lists the values found among the photos the modes and the columns before it
//! let through, and the values chosen in it narrow what the next column sees.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::catalog::{Flag, Photo};

/// Which text of a photo the Text mode searches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextField {
    /// File name, title, caption, keywords, label, camera and lens.
    #[default]
    Any,
    Filename,
    Title,
    Caption,
    Keywords,
}

impl TextField {
    pub const ALL: [TextField; 5] = [TextField::Any, TextField::Filename, TextField::Title, TextField::Caption, TextField::Keywords];

    pub fn id(self) -> &'static str {
        match self {
            TextField::Any => "any",
            TextField::Filename => "filename",
            TextField::Title => "title",
            TextField::Caption => "caption",
            TextField::Keywords => "keywords",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextField::Any => "Any searchable field",
            TextField::Filename => "File name",
            TextField::Title => "Title",
            TextField::Caption => "Caption",
            TextField::Keywords => "Keywords",
        }
    }

    pub fn from_id(id: &str) -> TextField {
        Self::ALL.into_iter().find(|f| f.id() == id).unwrap_or_default()
    }
}

/// How the typed words are held against the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextRule {
    /// Every word appears somewhere (as part of a word or a whole one).
    #[default]
    ContainsAll,
    /// Any of the words appears.
    Contains,
    /// Every word appears as a whole word.
    ContainsWords,
    /// None of the words appears.
    DoesntContain,
    /// Some word of the text starts with one of the typed words.
    StartsWith,
    EndsWith,
}

impl TextRule {
    pub const ALL: [TextRule; 6] =
        [TextRule::ContainsAll, TextRule::Contains, TextRule::ContainsWords, TextRule::DoesntContain, TextRule::StartsWith, TextRule::EndsWith];

    pub fn id(self) -> &'static str {
        match self {
            TextRule::ContainsAll => "contains-all",
            TextRule::Contains => "contains",
            TextRule::ContainsWords => "contains-words",
            TextRule::DoesntContain => "doesnt-contain",
            TextRule::StartsWith => "starts-with",
            TextRule::EndsWith => "ends-with",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextRule::ContainsAll => "Contains all",
            TextRule::Contains => "Contains",
            TextRule::ContainsWords => "Contains words",
            TextRule::DoesntContain => "Doesn't contain",
            TextRule::StartsWith => "Starts with",
            TextRule::EndsWith => "Ends with",
        }
    }

    pub fn from_id(id: &str) -> TextRule {
        Self::ALL.into_iter().find(|r| r.id() == id).unwrap_or_default()
    }
}

/// How a photo's rating is held against the stars chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compare {
    #[default]
    AtLeast,
    Exactly,
    AtMost,
}

impl Compare {
    pub const ALL: [Compare; 3] = [Compare::AtLeast, Compare::Exactly, Compare::AtMost];

    pub fn id(self) -> &'static str {
        match self {
            Compare::AtLeast => "at-least",
            Compare::Exactly => "exactly",
            Compare::AtMost => "at-most",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Compare::AtLeast => "≥",
            Compare::Exactly => "=",
            Compare::AtMost => "≤",
        }
    }

    pub fn from_id(id: &str) -> Compare {
        Self::ALL.into_iter().find(|c| c.id() == id).unwrap_or_default()
    }
}

/// What a metadata column lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    Person,
    Date,
    Camera,
    Lens,
    Aperture,
    Iso,
    FocalLength,
    Keyword,
    Location,
    FileType,
    Label,
}

impl ColumnKind {
    pub const ALL: [ColumnKind; 11] = [
        ColumnKind::Date,
        ColumnKind::Camera,
        ColumnKind::Lens,
        ColumnKind::Aperture,
        ColumnKind::Iso,
        ColumnKind::FocalLength,
        ColumnKind::Keyword,
        ColumnKind::Person,
        ColumnKind::Location,
        ColumnKind::FileType,
        ColumnKind::Label,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ColumnKind::Date => "date",
            ColumnKind::Camera => "camera",
            ColumnKind::Lens => "lens",
            ColumnKind::Aperture => "aperture",
            ColumnKind::Iso => "iso",
            ColumnKind::FocalLength => "focal-length",
            ColumnKind::Keyword => "keyword",
            ColumnKind::Person => "person",
            ColumnKind::Location => "location",
            ColumnKind::FileType => "file-type",
            ColumnKind::Label => "label",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColumnKind::Date => "Date",
            ColumnKind::Camera => "Camera",
            ColumnKind::Lens => "Lens",
            ColumnKind::Aperture => "Aperture",
            ColumnKind::Iso => "ISO",
            ColumnKind::FocalLength => "Focal length",
            ColumnKind::Keyword => "Keyword",
            ColumnKind::Person => "Person",
            ColumnKind::Location => "Location",
            ColumnKind::FileType => "File type",
            ColumnKind::Label => "Label",
        }
    }

    /// What the column's first row is called, with how many values it stands for.
    pub fn all_label(self, values: usize) -> String {
        let (one, many) = match self {
            ColumnKind::Date => ("date", "dates"),
            ColumnKind::Camera => ("camera", "cameras"),
            ColumnKind::Lens => ("lens", "lenses"),
            ColumnKind::Aperture => ("aperture", "apertures"),
            ColumnKind::Iso => ("ISO speed", "ISO speeds"),
            ColumnKind::FocalLength => ("focal length", "focal lengths"),
            ColumnKind::Keyword => ("keyword", "keywords"),
            ColumnKind::Person => ("person", "people"),
            ColumnKind::Location => ("location", "locations"),
            ColumnKind::FileType => ("file type", "file types"),
            ColumnKind::Label => ("label", "labels"),
        };
        format!("All ({values} {})", if values == 1 { one } else { many })
    }

    pub fn from_id(id: &str) -> Option<ColumnKind> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// What the column calls a photo that has no value for it.
    fn unknown(self) -> &'static str {
        match self {
            ColumnKind::Date => "Unknown date",
            ColumnKind::Camera => "Unknown camera",
            ColumnKind::Lens => "Unknown lens",
            ColumnKind::Aperture => "Unknown aperture",
            ColumnKind::Iso => "Unknown ISO",
            ColumnKind::FocalLength => "Unknown focal length",
            ColumnKind::Keyword => "No keywords",
            ColumnKind::Person => "No confirmed people",
            ColumnKind::Location => "No location",
            ColumnKind::FileType => "Unknown type",
            ColumnKind::Label => "No label",
        }
    }

    /// The values a photo has in this column: one, or one for each keyword.
    pub fn values(self, photo: &Photo) -> Vec<String> {
        let or_unknown = |text: &str| if text.trim().is_empty() { self.unknown().to_string() } else { text.trim().to_string() };
        match self {
            ColumnKind::Date => vec![photo.capture_time.map_or_else(|| self.unknown().to_string(), |time| {
                time.date().format("%b %-d, %Y").to_string()
            })],
            ColumnKind::Camera => vec![or_unknown(&photo.exif.camera)],
            ColumnKind::Lens => vec![or_unknown(&photo.exif.lens)],
            ColumnKind::Aperture => vec![or_unknown(&photo.exif.aperture)],
            ColumnKind::Iso => vec![or_unknown(&photo.exif.iso)],
            ColumnKind::FocalLength => vec![or_unknown(&photo.exif.focal)],
            ColumnKind::Keyword => {
                if photo.keywords.is_empty() {
                    vec![self.unknown().to_string()]
                } else {
                    photo.keywords.clone()
                }
            }
            ColumnKind::Person => {
                if photo.people.is_empty() { vec![self.unknown().into()] } else { photo.people.clone() }
            }
            ColumnKind::Location => {
                let names = crate::places::names_of(photo);
                if !names.is_empty() {
                    return (1..=names.len()).map(|depth| names[..depth].join(" › ")).collect();
                }
                vec![photo.gps().map_or_else(|| self.unknown().into(), |gps| format!("{:.1}°, {:.1}°", gps.lat, gps.lon))]
            }
            ColumnKind::FileType => vec![match photo.name.rsplit_once('.') {
                Some((_, extension)) if !extension.is_empty() && extension.len() <= 5 => extension.to_uppercase(),
                _ => self.unknown().to_string(),
            }],
            ColumnKind::Label => vec![or_unknown(&photo.label)],
        }
    }

    /// Where a value sorts in its column: numbers by size (apertures widest first, as ƒ/2.8
    /// comes before ƒ/8), dates by time, the rest by name, and "unknown" last.
    fn order(self, value: &str, earliest: i64) -> (u8, i64, String) {
        if value == self.unknown() {
            return (1, 0, String::new());
        }
        let number = || {
            let digits: String = value.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            (digits.parse::<f64>().unwrap_or(f64::MAX) * 100.0) as i64
        };
        match self {
            ColumnKind::Date => (0, earliest, String::new()),
            ColumnKind::Aperture | ColumnKind::Iso | ColumnKind::FocalLength => (0, number(), value.to_lowercase()),
            _ => (0, 0, value.to_lowercase()),
        }
    }
}

/// One metadata column: what it lists, and the values chosen in it (none chosen is all).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub kind: ColumnKind,
    pub selected: BTreeSet<String>,
}

impl Column {
    pub fn new(kind: ColumnKind) -> Column {
        Column { kind, selected: BTreeSet::new() }
    }
}

/// A value in a metadata column and how many photos have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facet {
    pub value: String,
    pub count: usize,
}

/// The most metadata columns the bar shows.
pub const MAX_COLUMNS: usize = 6;

/// The Library filter. See the module docs.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryFilter {
    pub text_on: bool,
    pub attribute_on: bool,
    pub metadata_on: bool,
    pub text: String,
    pub field: TextField,
    pub rule: TextRule,
    /// Picked, unflagged, rejected: none ticked is any flag.
    pub flags: [bool; 3],
    /// At least no stars is any rating.
    pub compare: Compare,
    pub stars: u8,
    /// The five colour labels, then "no label": none ticked is any.
    pub labels: [bool; 6],
    /// Edited (anything in Develop changed) or not; `None` is either.
    pub edited: Option<bool>,
    /// Virtual copies or masters; `None` is either.
    pub copies: Option<bool>,
    pub unresolved_masks: bool,
    pub columns: Vec<Column>,
    pub date_range: Option<crate::dates::DateRange>,
}

impl Default for LibraryFilter {
    fn default() -> Self {
        LibraryFilter {
            text_on: false,
            attribute_on: false,
            metadata_on: false,
            text: String::new(),
            field: TextField::Any,
            rule: TextRule::ContainsAll,
            flags: [false; 3],
            compare: Compare::AtLeast,
            stars: 0,
            labels: [false; 6],
            edited: None,
            copies: None,
            unresolved_masks: false,
            columns: Self::default_columns(),
            date_range: None,
        }
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

impl LibraryFilter {
    /// Lightroom's own first four columns.
    pub fn default_columns() -> Vec<Column> {
        [ColumnKind::Date, ColumnKind::Camera, ColumnKind::Lens, ColumnKind::Label].map(Column::new).to_vec()
    }

    /// Whether the Text mode asks for anything.
    fn text_active(&self) -> bool {
        self.text_on && !self.text.trim().is_empty()
    }

    fn rating_active(&self) -> bool {
        !(self.compare == Compare::AtLeast && self.stars == 0)
    }

    /// Whether the Attribute mode asks for anything.
    fn attribute_active(&self) -> bool {
        self.attribute_on && (self.flags.contains(&true) || self.rating_active() || self.labels.contains(&true) || self.edited.is_some() || self.copies.is_some() || self.unresolved_masks)
    }

    fn metadata_active(&self) -> bool {
        self.metadata_on && self.columns.iter().any(|c| !c.selected.is_empty())
    }

    /// Nothing is held back: every photo of the source shows.
    pub fn is_off(&self) -> bool {
        !(self.text_active() || self.attribute_active() || self.metadata_active() || self.date_range.is_some())
    }

    /// The same criteria with every mode switched off (the bar's None).
    pub fn switched_off(&self) -> LibraryFilter {
        LibraryFilter { text_on: false, attribute_on: false, metadata_on: false, date_range: None, ..self.clone() }
    }

    fn search_terms(&self) -> Vec<String> {
        if self.text_on {
            self.text.split_whitespace().map(str::to_lowercase).collect()
        } else {
            Vec::new()
        }
    }

    fn text_matches(&self, photo: &Photo, asked: &[String]) -> bool {
        if asked.is_empty() {
            return true;
        }
        let mut hay: Vec<&str> = Vec::new();
        let locations;
        match self.field {
            TextField::Any => {
                hay.extend([photo.name.as_str(), photo.title.as_str(), photo.caption.as_str(), photo.label.as_str()]);
                hay.extend([photo.exif.camera.as_str(), photo.exif.lens.as_str()]);
                hay.extend(photo.keywords.iter().map(String::as_str));
                locations = crate::places::names_of(photo);
                hay.extend(locations.iter().map(String::as_str));
            }
            TextField::Filename => hay.push(&photo.name),
            TextField::Title => hay.push(&photo.title),
            TextField::Caption => hay.push(&photo.caption),
            TextField::Keywords => hay.extend(photo.keywords.iter().map(String::as_str)),
        }
        let text = hay.join("\n").to_lowercase();
        match self.rule {
            TextRule::ContainsAll => asked.iter().all(|w| text.contains(w.as_str())),
            TextRule::Contains => asked.iter().any(|w| text.contains(w.as_str())),
            TextRule::DoesntContain => !asked.iter().any(|w| text.contains(w.as_str())),
            TextRule::ContainsWords => {
                let found = words(&text);
                asked.iter().all(|w| found.contains(w))
            }
            TextRule::StartsWith => words(&text).iter().any(|f| asked.iter().any(|w| f.starts_with(w.as_str()))),
            TextRule::EndsWith => words(&text).iter().any(|f| asked.iter().any(|w| f.ends_with(w.as_str()))),
        }
    }

    fn attribute_matches(&self, photo: &Photo, label_names: &[String; 5]) -> bool {
        if !self.attribute_on {
            return true;
        }
        if self.flags.contains(&true) {
            let flag = match photo.flag {
                Flag::Picked => 0,
                Flag::Unflagged => 1,
                Flag::Rejected => 2,
            };
            if !self.flags[flag] {
                return false;
            }
        }
        let rating_ok = match self.compare {
            Compare::AtLeast => photo.rating >= self.stars,
            Compare::Exactly => photo.rating == self.stars,
            Compare::AtMost => photo.rating <= self.stars,
        };
        if !rating_ok {
            return false;
        }
        if self.labels.contains(&true) {
            let index = if photo.label.is_empty() {
                Some(5)
            } else {
                label_names.iter().position(|name| name.eq_ignore_ascii_case(&photo.label))
            };
            if !index.is_some_and(|i| self.labels[i]) {
                return false;
            }
        }
        if self.edited.is_some_and(|edited| edited != photo.is_edited()) {
            return false;
        }
        if self.unresolved_masks && !crate::mask_finder::has_unresolved_masks(photo) {
            return false;
        }
        if self.copies.is_some_and(|copies| copies != photo.is_virtual_copy()) {
            return false;
        }
        true
    }

    fn column_matches(column: &Column, photo: &Photo) -> bool {
        column.selected.is_empty() || column.kind.values(photo).iter().any(|v| column.selected.contains(v))
    }

    /// Whether the modes and the first `columns` metadata columns let `photo` through.
    fn matches_up_to(&self, photo: &Photo, label_names: &[String; 5], columns: usize, asked: &[String]) -> bool {
        self.date_range.is_none_or(|range| range.matches(photo))
            && self.attribute_matches(photo, label_names)
            && self.text_matches(photo, asked)
            && (!self.metadata_on || self.columns.iter().take(columns).all(|c| Self::column_matches(c, photo)))
    }

    /// Whether the filter lets `photo` through. `label_names` are the catalog's names for the
    /// five colour labels.
    pub fn matcher<'a>(&'a self, label_names: &'a [String; 5]) -> impl Fn(&Photo) -> bool + 'a {
        let asked = self.search_terms();
        move |photo| self.matches_up_to(photo, label_names, self.columns.len(), &asked)
    }

    /// What each metadata column lists: its values among the photos the modes and the columns
    /// to its left let through, with how many photos have each. A value chosen in a column
    /// that no photo has any more is still listed, with a count of zero, so it can be let go.
    pub fn facets<'a>(&self, photos: impl Iterator<Item = &'a Photo> + Clone, label_names: &[String; 5]) -> Vec<Vec<Facet>> {
        let asked = self.search_terms();
        self.columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                let mut found: BTreeMap<String, (usize, i64)> = BTreeMap::new();
                for photo in photos.clone().filter(|p| self.matches_up_to(p, label_names, i, &asked)) {
                    let order = if column.kind == ColumnKind::Date {
                        photo.capture_time.map_or(i64::MAX, crate::capture_time::CaptureTime::local_seconds)
                    } else {
                        photo.captured_at
                    };
                    for value in column.kind.values(photo) {
                        let entry = found.entry(value).or_insert((0, i64::MAX));
                        entry.0 += 1;
                        entry.1 = entry.1.min(order);
                    }
                }
                for value in &column.selected {
                    found.entry(value.clone()).or_insert((0, i64::MAX));
                }
                let mut facets: Vec<(Facet, (u8, i64, String))> = found
                    .into_iter()
                    .map(|(value, (count, earliest))| {
                        let order = column.kind.order(&value, earliest);
                        (Facet { value, count }, order)
                    })
                    .collect();
                facets.sort_by(|a, b| a.1.cmp(&b.1));
                facets.into_iter().map(|(facet, _)| facet).collect()
            })
            .collect()
    }

    /// The filter as the old five-way control had it ("picked", "rated", "unrated",
    /// "rejected"), for catalogs last opened before the filter bar.
    pub fn from_legacy(id: &str) -> LibraryFilter {
        let mut filter = LibraryFilter { attribute_on: true, ..Default::default() };
        match id {
            "picked" => filter.flags[0] = true,
            "rated" => filter.stars = 3,
            "unrated" => filter.compare = Compare::Exactly,
            "rejected" => filter.flags[2] = true,
            _ => filter.attribute_on = false,
        }
        filter
    }

    pub fn to_json(&self) -> Value {
        json!({
            "text_on": self.text_on,
            "attribute_on": self.attribute_on,
            "metadata_on": self.metadata_on,
            "text": self.text,
            "field": self.field.id(),
            "rule": self.rule.id(),
            "flags": self.flags,
            "compare": self.compare.id(),
            "stars": self.stars,
            "labels": self.labels,
            "edited": self.edited,
            "copies": self.copies,
            "unresolved_masks": self.unresolved_masks,
            "date_range": self.date_range.map(crate::dates::DateRange::to_json),
            "columns": self.columns.iter().map(|c| json!({ "kind": c.kind.id(), "selected": c.selected })).collect::<Vec<_>>(),
        })
    }

    /// A stored filter. Anything missing or not understood takes its resting value.
    pub fn from_json(v: &Value) -> LibraryFilter {
        let flag = |key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
        let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default();
        let bools = |key: &str, out: &mut [bool]| {
            if let Some(list) = v.get(key).and_then(Value::as_array) {
                for (slot, value) in out.iter_mut().zip(list) {
                    *slot = value.as_bool().unwrap_or(false);
                }
            }
        };
        let mut filter = LibraryFilter {
            text_on: flag("text_on"),
            attribute_on: flag("attribute_on"),
            metadata_on: flag("metadata_on"),
            text: text("text").to_string(),
            field: TextField::from_id(text("field")),
            rule: TextRule::from_id(text("rule")),
            compare: Compare::from_id(text("compare")),
            stars: v.get("stars").and_then(Value::as_u64).unwrap_or(0).min(5) as u8,
            edited: v.get("edited").and_then(Value::as_bool),
            copies: v.get("copies").and_then(Value::as_bool),
            unresolved_masks: flag("unresolved_masks"),
            date_range: crate::dates::DateRange::from_json(&v["date_range"]),
            ..Default::default()
        };
        bools("flags", &mut filter.flags);
        bools("labels", &mut filter.labels);
        if let Some(columns) = v.get("columns").and_then(Value::as_array) {
            let columns: Vec<Column> = columns
                .iter()
                .filter_map(|c| {
                    let kind = ColumnKind::from_id(c.get("kind")?.as_str()?)?;
                    let selected = c.get("selected").and_then(Value::as_array).map(|s| s.iter().filter_map(Value::as_str).map(str::to_string).collect());
                    Some(Column { kind, selected: selected.unwrap_or_default() })
                })
                .take(MAX_COLUMNS)
                .collect();
            if !columns.is_empty() {
                filter.columns = columns;
            }
        }
        filter
    }
}

/// A named filter.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterPreset {
    pub name: String,
    pub filter: LibraryFilter,
}

/// The presets that come with the app, Lightroom's among them.
pub fn builtin_presets() -> Vec<FilterPreset> {
    let attribute = |edit: &dyn Fn(&mut LibraryFilter)| {
        let mut filter = LibraryFilter { attribute_on: true, ..Default::default() };
        edit(&mut filter);
        filter
    };
    vec![
        FilterPreset { name: "Filters off".into(), filter: LibraryFilter::default() },
        FilterPreset { name: "Flagged".into(), filter: attribute(&|f| f.flags[0] = true) },
        FilterPreset { name: "Rated".into(), filter: attribute(&|f| f.stars = 1) },
        FilterPreset { name: "Unrated".into(), filter: attribute(&|f| f.compare = Compare::Exactly) },
        FilterPreset { name: "Rejected".into(), filter: attribute(&|f| f.flags[2] = true) },
        FilterPreset { name: "Edited".into(), filter: attribute(&|f| f.edited = Some(true)) },
        FilterPreset { name: "Default columns".into(), filter: LibraryFilter { metadata_on: true, ..Default::default() } },
    ]
}

/// The person's saved filters, kept in a file beside the other presets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterPresets {
    pub user: Vec<FilterPreset>,
}

impl FilterPresets {
    pub fn load(path: &Path) -> FilterPresets {
        let Ok(text) = std::fs::read_to_string(path) else { return FilterPresets::default() };
        let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text) else { return FilterPresets::default() };
        let user = list
            .iter()
            .filter_map(|p| {
                let name = p.get("name")?.as_str()?.trim().to_string();
                (!name.is_empty()).then(|| FilterPreset { name, filter: LibraryFilter::from_json(p.get("filter").unwrap_or(&Value::Null)) })
            })
            .collect();
        FilterPresets { user }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        // A page keeps no files: nothing is kept from one visit to the next yet (webasm/plan.md).
        if !crate::host::FILES {
            return Ok(());
        }
        let list: Vec<Value> = self.user.iter().map(|p| json!({ "name": p.name, "filter": p.filter.to_json() })).collect();
        let text = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text).map_err(|e| e.to_string())
    }

    /// Every preset, the built-in ones first.
    pub fn all(&self) -> Vec<FilterPreset> {
        let mut all = builtin_presets();
        all.extend(self.user.iter().cloned());
        all
    }

    /// The presets' names as the menu lists them: the person's own, then the built-in ones.
    pub fn menu_names(&self) -> Vec<String> {
        self.user.iter().map(|p| p.name.clone()).chain(builtin_presets().into_iter().map(|p| p.name)).collect()
    }

    /// The preset `filter` is, if it is one exactly.
    pub fn current(&self, filter: &LibraryFilter) -> Option<String> {
        // "Filters off" is any filter with nothing switched on, whatever is set behind it.
        if !(filter.text_on || filter.attribute_on || filter.metadata_on) {
            return Some("Filters off".into());
        }
        self.all().into_iter().find(|p| p.filter == *filter).map(|p| p.name)
    }

    pub fn is_user(&self, name: &str) -> bool {
        self.user.iter().any(|p| p.name == name)
    }

    /// Save `filter` under `name`, replacing a saved preset of that name. A built-in preset's
    /// name can't be taken; the name actually used is returned.
    pub fn put(&mut self, name: &str, filter: LibraryFilter) -> String {
        let mut name = name.trim().to_string();
        if name.is_empty() || builtin_presets().iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            name = format!("{} (mine)", if name.is_empty() { "Filter" } else { &name });
        }
        match self.user.iter_mut().find(|p| p.name == name) {
            Some(preset) => preset.filter = filter,
            None => self.user.push(FilterPreset { name: name.clone(), filter }),
        }
        name
    }

    pub fn remove(&mut self, name: &str) {
        self.user.retain(|p| p.name != name);
    }
}

/// Where the saved filters are kept.
pub fn presets_path() -> PathBuf {
    // A run on a chosen catalog (tests, manual checks) keeps its presets beside that catalog,
    // as it leaves the app preferences alone.
    match crate::app_paths::catalog_override() {
        Some(catalog) => catalog.with_file_name("filter-presets.json"),
        None => crate::prefs::default_path().with_file_name("filter-presets.json"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, default_label_names};

    fn sample() -> (Catalog, [String; 5]) {
        (Catalog::sample(), default_label_names())
    }

    fn passing(filter: &LibraryFilter, catalog: &Catalog, names: &[String; 5]) -> Vec<usize> {
        let matches = filter.matcher(names);
        catalog.photos().iter().filter(|p| matches(p)).map(|p| p.id).collect()
    }

    /// The backlog's example: four stars or more, picked, shot with the 24–70 at ƒ/8 or wider.
    pub(crate) fn the_example() -> LibraryFilter {
        let mut filter = LibraryFilter { attribute_on: true, metadata_on: true, stars: 4, ..Default::default() };
        filter.flags[0] = true;
        filter.columns = vec![Column::new(ColumnKind::Lens), Column::new(ColumnKind::Aperture)];
        filter.columns[0].selected.insert("24–70 mm ƒ/2.8".into());
        filter.columns[1].selected.extend(["ƒ/2.8", "ƒ/4", "ƒ/5.6", "ƒ/8"].map(String::from));
        filter
    }

    #[test]
    fn the_backlogs_example_finds_exactly_those_photos() {
        let (mut catalog, names) = sample();
        // Make sure the sample has photos on both sides of every criterion.
        for (id, rating, flag) in [(0, 5, Flag::Picked), (1, 4, Flag::Picked), (2, 5, Flag::Picked), (3, 4, Flag::Unflagged), (4, 3, Flag::Picked), (5, 5, Flag::Picked)] {
            let photo = catalog.photo_mut(id);
            (photo.rating, photo.flag) = (rating, flag);
        }
        catalog.photo_mut(5).exif.lens = "70–200 mm ƒ/2.8".into();
        let filter = the_example();
        let by_hand: Vec<usize> = catalog
            .photos()
            .iter()
            .filter(|p| {
                let aperture: f32 = p.exif.aperture.trim_start_matches("ƒ/").parse().unwrap();
                p.rating >= 4 && p.picked() && p.exif.lens.starts_with("24–70") && aperture <= 8.0
            })
            .map(|p| p.id)
            .collect();
        let found = passing(&filter, &catalog, &names);
        assert_eq!(found, by_hand);
        // Photo 2 is at ƒ/11, 3 isn't picked, 4 has three stars, 5 is another lens.
        assert!(found.contains(&0) && found.contains(&1) && !found.iter().any(|id| [2, 3, 4, 5].contains(id)), "{found:?}");
        // It survives being saved.
        assert_eq!(LibraryFilter::from_json(&filter.to_json()), filter);
    }

    #[test]
    fn a_mode_only_asks_while_it_is_on() {
        let (catalog, names) = sample();
        let all = catalog.photos().len();
        let mut filter = LibraryFilter { stars: 5, compare: Compare::Exactly, ..Default::default() };
        filter.columns[2].selected.insert("No such lens".into());
        filter.text = "zzzz".into();
        assert!(filter.is_off());
        assert_eq!(passing(&filter, &catalog, &names).len(), all, "nothing is on");
        filter.attribute_on = true;
        let five = passing(&filter, &catalog, &names);
        assert!(five.iter().all(|&id| catalog.photo(id).rating == 5) && five.len() < all);
        filter.metadata_on = true;
        assert!(passing(&filter, &catalog, &names).is_empty());
        assert_eq!(passing(&filter.switched_off(), &catalog, &names).len(), all, "None lets everything through and forgets nothing");
        assert_eq!(filter.switched_off().stars, 5);
    }

    #[test]
    fn attributes_hold_ratings_flags_labels_edits_and_copies() {
        let (mut catalog, names) = sample();
        catalog.photo_mut(0).label = "Red".into();
        catalog.photo_mut(1).label = "blue".into();
        let on = || LibraryFilter { attribute_on: true, ..Default::default() };
        let count = |filter: &LibraryFilter| passing(filter, &catalog, &names);
        for (compare, stars) in [(Compare::AtLeast, 3), (Compare::Exactly, 0), (Compare::AtMost, 2)] {
            let filter = LibraryFilter { compare, stars, ..on() };
            let expected: Vec<usize> = catalog
                .photos()
                .iter()
                .filter(|p| match compare {
                    Compare::AtLeast => p.rating >= stars,
                    Compare::Exactly => p.rating == stars,
                    Compare::AtMost => p.rating <= stars,
                })
                .map(|p| p.id)
                .collect();
            assert_eq!(count(&filter), expected, "{compare:?} {stars}");
        }
        // Two flags ticked is either of them.
        let mut flags = on();
        flags.flags = [true, false, true];
        assert!(count(&flags).iter().all(|&id| catalog.photo(id).flag != Flag::Unflagged));
        // Labels go by the catalog's names, whatever their case; the sixth is "no label".
        let mut labels = on();
        labels.labels[0] = true;
        assert_eq!(count(&labels), [0]);
        labels.labels[3] = true;
        assert_eq!(count(&labels), [0, 1]);
        let mut none = on();
        none.labels[5] = true;
        assert_eq!(count(&none).len(), catalog.photos().len() - 2);
        // Edited and unedited split the catalog between them.
        let edited = count(&LibraryFilter { edited: Some(true), ..on() });
        let unedited = count(&LibraryFilter { edited: Some(false), ..on() });
        assert!(edited.iter().all(|&id| catalog.photo(id).is_edited()));
        assert_eq!(edited.len() + unedited.len(), catalog.photos().len());
        // Masters only: the sample has no virtual copies.
        assert_eq!(count(&LibraryFilter { copies: Some(false), ..on() }).len(), catalog.photos().len());
        assert!(count(&LibraryFilter { copies: Some(true), ..on() }).is_empty());
    }

    #[test]
    fn text_rules_read_the_chosen_field() {
        let (mut catalog, names) = sample();
        {
            let photo = catalog.photo_mut(0);
            photo.title = "Evening light".into();
            photo.caption = "The lake at dusk".into();
            photo.keywords = vec!["landscape".into(), "sunset".into()];
        }
        let hits = |text: &str, field: TextField, rule: TextRule| {
            let filter = LibraryFilter { text_on: true, text: text.into(), field, rule, ..Default::default() };
            passing(&filter, &catalog, &names).contains(&0)
        };
        assert!(hits("even lake", TextField::Any, TextRule::ContainsAll), "parts of words, anywhere");
        assert!(!hits("even river", TextField::Any, TextRule::ContainsAll));
        assert!(hits("even river", TextField::Any, TextRule::Contains), "any of them");
        assert!(!hits("even", TextField::Any, TextRule::ContainsWords), "whole words only");
        assert!(hits("evening lake", TextField::Any, TextRule::ContainsWords));
        assert!(!hits("lake", TextField::Title, TextRule::ContainsAll), "the caption isn't the title");
        assert!(hits("lake", TextField::Caption, TextRule::ContainsAll));
        assert!(hits("sun", TextField::Keywords, TextRule::StartsWith));
        assert!(!hits("set", TextField::Keywords, TextRule::StartsWith));
        assert!(hits("set", TextField::Keywords, TextRule::EndsWith));
        assert!(hits("river", TextField::Any, TextRule::DoesntContain));
        assert!(!hits("dusk", TextField::Any, TextRule::DoesntContain));
        assert!(hits("DSC_0412", TextField::Filename, TextRule::ContainsAll), "case doesn't matter");
        assert!(hits("24–70", TextField::Any, TextRule::ContainsAll), "the lens is searchable");
    }

    #[test]
    fn columns_count_and_narrow_from_left_to_right() {
        let (catalog, names) = sample();
        let mut filter = LibraryFilter { metadata_on: true, ..Default::default() };
        filter.columns = vec![Column::new(ColumnKind::Aperture), Column::new(ColumnKind::Iso), Column::new(ColumnKind::Keyword)];
        let facets = filter.facets(catalog.photos().iter(), &names);
        // Widest first, as numbers; every photo is counted once.
        let apertures: Vec<&str> = facets[0].iter().map(|f| f.value.as_str()).collect();
        assert_eq!(apertures, ["ƒ/2.8", "ƒ/4", "ƒ/5.6", "ƒ/8", "ƒ/11"]);
        assert_eq!(facets[0].iter().map(|f| f.count).sum::<usize>(), catalog.photos().len());
        assert_eq!(facets[1].iter().map(|f| f.value.as_str()).collect::<Vec<_>>(), ["ISO 100", "ISO 400"]);
        // A photo counts under each of its keywords.
        let keyword_total: usize = facets[2].iter().map(|f| f.count).sum();
        assert!(keyword_total > catalog.photos().len());
        // Choosing an aperture narrows the columns to its right, not its own.
        filter.columns[0].selected.insert("ƒ/8".into());
        let narrowed = filter.facets(catalog.photos().iter(), &names);
        assert_eq!(narrowed[0], facets[0], "a column goes on listing everything it could show");
        let at_f8 = catalog.photos().iter().filter(|p| p.exif.aperture == "ƒ/8").count();
        assert_eq!(narrowed[1].iter().map(|f| f.count).sum::<usize>(), at_f8);
        // A chosen value nothing has any more stays listed, at zero.
        filter.columns[1].selected.insert("ISO 25600".into());
        let stale = filter.facets(catalog.photos().iter(), &names);
        assert!(stale[1].iter().any(|f| f.value == "ISO 25600" && f.count == 0));
        assert!(stale[2].is_empty() || stale[2].iter().all(|f| f.count == 0), "and nothing passes it");
        // The other kinds give every photo a value.
        for kind in ColumnKind::ALL {
            for photo in catalog.photos() {
                assert!(!kind.values(photo).is_empty() && kind.values(photo).iter().all(|v| !v.is_empty()), "{kind:?}");
            }
        }
        assert_eq!(ColumnKind::FileType.values(catalog.photo(0)), ["ARW"]);
        assert_eq!(ColumnKind::Date.values(catalog.photo(0)), ["Sep 28, 2026"]);
    }

    #[test]
    fn stored_filters_round_trip_and_old_ones_are_read() {
        let mut filter = the_example();
        filter.text_on = true;
        filter.text = "lake".into();
        filter.field = TextField::Keywords;
        filter.rule = TextRule::StartsWith;
        filter.labels[5] = true;
        filter.edited = Some(false);
        filter.copies = Some(true);
        assert_eq!(LibraryFilter::from_json(&filter.to_json()), filter);
        assert_eq!(LibraryFilter::from_json(&Value::Null), LibraryFilter::default());
        // The old control's choices.
        let names = default_label_names();
        let catalog = Catalog::sample();
        let rated = LibraryFilter::from_legacy("rated");
        assert!(passing(&rated, &catalog, &names).iter().all(|&id| catalog.photo(id).rating >= 3));
        assert!(passing(&LibraryFilter::from_legacy("unrated"), &catalog, &names).iter().all(|&id| catalog.photo(id).rating == 0));
        assert!(LibraryFilter::from_legacy("all").is_off());
    }

    #[test]
    fn presets_are_saved_found_and_removed() {
        let dir = std::env::temp_dir().join(format!("laika-filter-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("filter-presets.json");
        let mut presets = FilterPresets::load(&path);
        assert!(presets.user.is_empty());
        assert_eq!(presets.current(&LibraryFilter::default()).as_deref(), Some("Filters off"));
        assert_eq!(presets.current(&LibraryFilter::from_legacy("picked")).as_deref(), Some("Flagged"));
        assert_eq!(presets.current(&the_example()), None, "not a preset yet");
        let name = presets.put("  Keepers, 24–70  ", the_example());
        assert_eq!(name, "Keepers, 24–70");
        assert_eq!(presets.put("flagged", the_example()), "flagged (mine)", "a built-in name is left alone");
        presets.save(&path).unwrap();
        let again = FilterPresets::load(&path);
        assert_eq!(again, presets);
        assert_eq!(again.current(&the_example()).as_deref(), Some("Keepers, 24–70"));
        assert!(again.is_user("Keepers, 24–70") && !again.is_user("Flagged"));
        presets.remove("Keepers, 24–70");
        assert!(!presets.is_user("Keepers, 24–70"));
        std::fs::remove_dir_all(dir).ok();
    }
}
