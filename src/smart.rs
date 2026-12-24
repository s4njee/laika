//! Smart collections (L33): rules a photo either meets or doesn't, so the collection is
//! whatever meets them right now.
//!
//! A smart collection is a list of rules and whether a photo must meet all of them or any
//! one. A rule is a field of the photo, a way of holding it against a value, and the value
//! (kept as text: a number, some words, a date as `YYYY-MM-DD`, or one of a field's choices).
//! Nothing is stored about which photos are in: [`Smart::matches`] is asked each time.

use chrono::{Local, NaiveDate, TimeZone};
use serde_json::{Value, json};

use crate::catalog::{Flag, Photo};

/// What kind of value a field has, which decides the ways it can be compared and the control
/// the editor shows for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Number,
    Text,
    Date,
    /// One of a fixed list (see [`Field::choices`]).
    Choice,
    /// Yes or no; the rule has no value.
    Truth,
}

/// What a rule looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Rating,
    Flag,
    Label,
    /// Whether anything in Develop has been changed.
    HasEdits,
    /// When the photo was last changed in Develop.
    EditDate,
    CaptureDate,
    /// File name, title, caption, keywords, camera and lens.
    AnyText,
    Filename,
    Title,
    Caption,
    Keywords,
    Person,
    Camera,
    Lens,
    Aperture,
    Iso,
    FocalLength,
    FileType,
    Folder,
    IsCopy,
    PlaceName,
    WithinLocation,
}

/// How a rule holds the field against its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Is,
    IsNot,
    AtLeast,
    AtMost,
    Contains,
    DoesntContain,
    StartsWith,
    EndsWith,
    IsEmpty,
    IsNotEmpty,
    /// A date within this many days of now.
    InLast,
    NotInLast,
    After,
    Before,
    IsTrue,
    IsFalse,
}

impl Op {
    pub fn id(self) -> &'static str {
        match self {
            Op::Is => "is",
            Op::IsNot => "is-not",
            Op::AtLeast => "at-least",
            Op::AtMost => "at-most",
            Op::Contains => "contains",
            Op::DoesntContain => "doesnt-contain",
            Op::StartsWith => "starts-with",
            Op::EndsWith => "ends-with",
            Op::IsEmpty => "is-empty",
            Op::IsNotEmpty => "is-not-empty",
            Op::InLast => "in-last",
            Op::NotInLast => "not-in-last",
            Op::After => "after",
            Op::Before => "before",
            Op::IsTrue => "is-true",
            Op::IsFalse => "is-false",
        }
    }

    /// How the editor words it, for a field of `kind`.
    pub fn label(self, kind: Kind) -> &'static str {
        match (self, kind) {
            (Op::Is, Kind::Date) => "is on",
            (Op::Is, _) => "is",
            (Op::IsNot, _) => "is not",
            (Op::AtLeast, _) => "is at least",
            (Op::AtMost, _) => "is at most",
            (Op::Contains, _) => "contains",
            (Op::DoesntContain, _) => "doesn't contain",
            (Op::StartsWith, _) => "starts with",
            (Op::EndsWith, _) => "ends with",
            (Op::IsEmpty, _) => "is empty",
            (Op::IsNotEmpty, _) => "isn't empty",
            (Op::InLast, _) => "is in the last (days)",
            (Op::NotInLast, _) => "is not in the last (days)",
            (Op::After, _) => "is after",
            (Op::Before, _) => "is before",
            (Op::IsTrue, _) => "is true",
            (Op::IsFalse, _) => "is false",
        }
    }

    /// Whether the rule needs a value beside it (a truth and "is empty" don't).
    pub fn takes_value(self) -> bool {
        !matches!(self, Op::IsEmpty | Op::IsNotEmpty | Op::IsTrue | Op::IsFalse)
    }

    /// For a date: whether the value is a number of days rather than a day.
    pub fn takes_days(self) -> bool {
        matches!(self, Op::InLast | Op::NotInLast)
    }

    const ALL: [Op; 16] = [
        Op::Is,
        Op::IsNot,
        Op::AtLeast,
        Op::AtMost,
        Op::Contains,
        Op::DoesntContain,
        Op::StartsWith,
        Op::EndsWith,
        Op::IsEmpty,
        Op::IsNotEmpty,
        Op::InLast,
        Op::NotInLast,
        Op::After,
        Op::Before,
        Op::IsTrue,
        Op::IsFalse,
    ];

    pub fn from_id(id: &str) -> Option<Op> {
        Self::ALL.into_iter().find(|op| op.id() == id)
    }
}

impl Field {
    pub const ALL: [Field; 22] = [
        Field::Rating,
        Field::Flag,
        Field::Label,
        Field::HasEdits,
        Field::EditDate,
        Field::CaptureDate,
        Field::AnyText,
        Field::Filename,
        Field::Title,
        Field::Caption,
        Field::Keywords,
        Field::Person,
        Field::Camera,
        Field::Lens,
        Field::Aperture,
        Field::Iso,
        Field::FocalLength,
        Field::FileType,
        Field::Folder,
        Field::IsCopy,
        Field::PlaceName,
        Field::WithinLocation,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Field::Rating => "rating",
            Field::Flag => "flag",
            Field::Label => "label",
            Field::HasEdits => "has-edits",
            Field::EditDate => "edit-date",
            Field::CaptureDate => "capture-date",
            Field::AnyText => "any-text",
            Field::Filename => "filename",
            Field::Title => "title",
            Field::Caption => "caption",
            Field::Keywords => "keywords",
            Field::Person => "person",
            Field::Camera => "camera",
            Field::Lens => "lens",
            Field::Aperture => "aperture",
            Field::Iso => "iso",
            Field::FocalLength => "focal-length",
            Field::FileType => "file-type",
            Field::Folder => "folder",
            Field::IsCopy => "is-copy",
            Field::PlaceName => "place-name",
            Field::WithinLocation => "within-location",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::Rating => "Rating",
            Field::Flag => "Flag",
            Field::Label => "Label",
            Field::HasEdits => "Has adjustments",
            Field::EditDate => "Edit date",
            Field::CaptureDate => "Capture date",
            Field::AnyText => "Any searchable text",
            Field::Filename => "File name",
            Field::Title => "Title",
            Field::Caption => "Caption",
            Field::Keywords => "Keywords",
            Field::Person => "Person",
            Field::Camera => "Camera",
            Field::Lens => "Lens",
            Field::Aperture => "Aperture",
            Field::Iso => "ISO",
            Field::FocalLength => "Focal length",
            Field::FileType => "File type",
            Field::Folder => "Folder",
            Field::IsCopy => "Is a virtual copy",
            Field::PlaceName => "Place name",
            Field::WithinLocation => "Within distance of place",
        }
    }

    pub fn from_id(id: &str) -> Option<Field> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    pub fn kind(self) -> Kind {
        match self {
            Field::Rating | Field::Aperture | Field::Iso | Field::FocalLength => Kind::Number,
            Field::Flag | Field::Label => Kind::Choice,
            Field::HasEdits | Field::IsCopy => Kind::Truth,
            Field::EditDate | Field::CaptureDate => Kind::Date,
            _ => Kind::Text,
        }
    }

    /// The ways this field can be compared, the usual one first.
    pub fn ops(self) -> &'static [Op] {
        if self == Field::WithinLocation { return &[Op::Is]; }
        if self == Field::Person { return &[Op::Is, Op::IsNot, Op::Contains, Op::IsEmpty, Op::IsNotEmpty]; }
        match self.kind() {
            Kind::Number => &[Op::AtLeast, Op::AtMost, Op::Is, Op::IsNot],
            Kind::Text => &[Op::Contains, Op::DoesntContain, Op::StartsWith, Op::EndsWith, Op::Is, Op::IsEmpty, Op::IsNotEmpty],
            Kind::Date => &[Op::InLast, Op::NotInLast, Op::After, Op::Before, Op::Is],
            Kind::Choice => &[Op::Is, Op::IsNot],
            Kind::Truth => &[Op::IsTrue, Op::IsFalse],
        }
    }

    /// The values a choice field can take, as (what is stored, what is shown).
    pub fn choices(self, label_names: &[String; 5]) -> Vec<(String, String)> {
        match self {
            Field::Flag => [("picked", "Picked"), ("unflagged", "Unflagged"), ("rejected", "Rejected")].map(|(id, label)| (id.to_string(), label.to_string())).to_vec(),
            Field::Label => {
                let mut choices: Vec<(String, String)> = label_names.iter().map(|name| (name.clone(), name.clone())).collect();
                choices.push((String::new(), "None".into()));
                choices
            }
            _ => Vec::new(),
        }
    }

    /// The rule a new row for this field starts as.
    pub fn default_rule(self, label_names: &[String; 5]) -> Rule {
        let op = self.ops()[0];
        let value = match self {
            Field::Rating => "3".to_string(),
            Field::Aperture => "8".into(),
            Field::Iso => "800".into(),
            Field::FocalLength => "50".into(),
            Field::EditDate | Field::CaptureDate => "7".into(),
            Field::Flag | Field::Label => self.choices(label_names)[0].0.clone(),
            _ => String::new(),
        };
        Rule { field: self, op, value }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    pub value: String,
}

/// The first number written in `text` ("ƒ/5.6" is 5.6, "ISO 400" is 400).
fn number_in(text: &str) -> Option<f64> {
    let digits: String = text.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    digits.parse().ok()
}

/// The seconds a day starts and ends at, in local time, for a date written `YYYY-MM-DD`.
fn day_span(date: &str) -> Option<(i64, i64)> {
    let day = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    let start = Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest()?.timestamp();
    Some((start, start + 86_400))
}

impl Rule {
    /// Whether `photo` meets the rule at the time `now` (seconds since 1970).
    pub fn matches(&self, photo: &Photo, now: i64, label_names: &[String; 5]) -> bool {
        if self.field == Field::WithinLocation {
            return crate::places::radius_rule(&self.value)
                .zip(photo.gps()).is_some_and(|((km, center), at)| center.distance(at) <= km);
        }
        match self.field.kind() {
            Kind::Truth => {
                let truth = match self.field {
                    Field::HasEdits => photo.is_edited(),
                    _ => photo.is_virtual_copy(),
                };
                truth == (self.op != Op::IsFalse)
            }
            Kind::Number => {
                let have = match self.field {
                    Field::Rating => Some(photo.rating as f64),
                    Field::Aperture => number_in(&photo.exif.aperture),
                    Field::Iso => number_in(&photo.exif.iso),
                    _ => number_in(&photo.exif.focal),
                };
                let (Some(have), Some(want)) = (have, number_in(&self.value)) else {
                    // A photo without the number is only "not" whatever is asked.
                    return self.op == Op::IsNot;
                };
                match self.op {
                    Op::AtLeast => have >= want,
                    Op::AtMost => have <= want,
                    Op::IsNot => have != want,
                    _ => have == want,
                }
            }
            Kind::Choice => {
                let is = match self.field {
                    Field::Flag => {
                        let flag = match photo.flag {
                            Flag::Picked => "picked",
                            Flag::Unflagged => "unflagged",
                            Flag::Rejected => "rejected",
                        };
                        flag == self.value
                    }
                    // A label by the catalog's name for it, whatever its case; no value is no label.
                    _ => photo.label.eq_ignore_ascii_case(&self.value) && (self.value.is_empty() || label_names.iter().any(|n| n.eq_ignore_ascii_case(&self.value))),
                };
                is == (self.op != Op::IsNot)
            }
            Kind::Date => {
                let when = match self.field {
                    Field::EditDate => photo.edited_at,
                    _ => photo.capture_time.map(crate::capture_time::CaptureTime::order_seconds),
                };
                // A missing date cannot fall in a date range.
                let Some(when) = when else { return self.op == Op::NotInLast };
                match self.op {
                    Op::InLast | Op::NotInLast => {
                        let days = number_in(&self.value).unwrap_or(0.0);
                        let within = when <= now && (now - when) as f64 <= days * 86_400.0;
                        within == (self.op == Op::InLast)
                    }
                    _ => {
                        let Some((start, end)) = day_span(&self.value) else { return false };
                        match self.op {
                            Op::After => when >= end,
                            Op::Before => when < start,
                            _ => when >= start && when < end,
                        }
                    }
                }
            }
            Kind::Text => {
                let mut texts: Vec<&str> = Vec::new();
                let file_type;
                let locations;
                match self.field {
                    Field::AnyText => {
                        texts.extend([photo.name.as_str(), photo.title.as_str(), photo.caption.as_str(), photo.exif.camera.as_str(), photo.exif.lens.as_str()]);
                        texts.extend(photo.keywords.iter().map(String::as_str));
                        locations = crate::places::names_of(photo);
                        texts.extend(locations.iter().map(String::as_str));
                    }
                    Field::Filename => texts.push(&photo.name),
                    Field::Title => texts.push(&photo.title),
                    Field::Caption => texts.push(&photo.caption),
                    Field::Keywords => texts.extend(photo.keywords.iter().map(String::as_str)),
                    Field::Person => texts.extend(photo.people.iter().map(String::as_str)),
                    Field::Camera => texts.push(&photo.exif.camera),
                    Field::Lens => texts.push(&photo.exif.lens),
                    Field::Folder => texts.push(&photo.folder),
                    Field::PlaceName => {
                        locations = crate::places::names_of(photo);
                        texts.extend(locations.iter().map(String::as_str));
                    }
                    _ => {
                        file_type = photo.name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
                        texts.push(&file_type);
                    }
                }
                let want = self.value.trim().to_lowercase();
                let texts: Vec<String> = texts.into_iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
                match self.op {
                    Op::IsEmpty => texts.is_empty(),
                    Op::IsNotEmpty => !texts.is_empty(),
                    // Each keyword (or other text) is held against the value on its own.
                    Op::Contains => texts.iter().any(|t| t.contains(&want)),
                    Op::DoesntContain => !texts.iter().any(|t| t.contains(&want)),
                    Op::StartsWith => texts.iter().any(|t| t.starts_with(&want)),
                    Op::EndsWith => texts.iter().any(|t| t.ends_with(&want)),
                    Op::IsNot => !texts.contains(&want),
                    _ => texts.contains(&want),
                }
            }
        }
    }

    /// The rule in words, e.g. "Rating is at least 3".
    pub fn describe(&self) -> String {
        let kind = self.field.kind();
        let words = self.op.label(kind);
        match (self.op, kind) {
            (Op::InLast, _) => format!("{} is in the last {} days", self.field.label(), self.value),
            (Op::NotInLast, _) => format!("{} is not in the last {} days", self.field.label(), self.value),
            (_, Kind::Truth) => match (self.field, self.op) {
                (Field::HasEdits, Op::IsFalse) => "Has no adjustments".into(),
                (Field::IsCopy, Op::IsFalse) => "Is not a virtual copy".into(),
                (field, _) => field.label().to_string(),
            },
            (op, _) if !op.takes_value() => format!("{} {words}", self.field.label()),
            (_, Kind::Choice) if self.value.is_empty() => format!("{} {words} none", self.field.label()),
            _ => format!("{} {words} {}", self.field.label(), self.value),
        }
    }
}

/// A smart collection's rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Smart {
    /// Every rule must hold (otherwise any one is enough).
    pub match_all: bool,
    pub rules: Vec<Rule>,
}

impl Smart {
    /// The rule the sample catalog's "Five stars" collection has always had.
    pub fn five_stars() -> Smart {
        Smart { match_all: true, rules: vec![Rule { field: Field::Rating, op: Op::Is, value: "5".into() }] }
    }

    /// Whether `photo` belongs at the time `now`. A collection without rules holds nothing.
    pub fn matches(&self, photo: &Photo, now: i64, label_names: &[String; 5]) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        if self.match_all {
            self.rules.iter().all(|rule| rule.matches(photo, now, label_names))
        } else {
            self.rules.iter().any(|rule| rule.matches(photo, now, label_names))
        }
    }

    /// The rules in words, for a tooltip.
    pub fn describe(&self) -> String {
        let rules: Vec<String> = self.rules.iter().map(Rule::describe).collect();
        rules.join(if self.match_all { " and " } else { " or " })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "match": if self.match_all { "all" } else { "any" },
            "rules": self.rules.iter().map(|r| json!({ "field": r.field.id(), "op": r.op.id(), "value": r.value })).collect::<Vec<_>>(),
        })
    }

    /// Stored rules. A rule this build doesn't understand is left out rather than guessed at.
    pub fn from_json(v: &Value) -> Option<Smart> {
        let rules = v
            .get("rules")?
            .as_array()?
            .iter()
            .filter_map(|r| {
                let field = Field::from_id(r.get("field")?.as_str()?)?;
                let op = Op::from_id(r.get("op")?.as_str()?).filter(|op| field.ops().contains(op))?;
                Some(Rule { field, op, value: r.get("value").and_then(Value::as_str).unwrap_or_default().to_string() })
            })
            .collect();
        Some(Smart { match_all: v.get("match").and_then(Value::as_str) != Some("any"), rules })
    }

    /// What the catalog database keeps in a collection's `smart` column.
    pub fn to_stored(&self) -> String {
        self.to_json().to_string()
    }

    /// Read that column: rules as JSON, or the one name catalogs had before there were rules.
    pub fn from_stored(text: &str) -> Option<Smart> {
        if text == "five-stars" {
            return Some(Smart::five_stars());
        }
        Smart::from_json(&serde_json::from_str(text).ok()?)
    }
}

/// The built-in On this day collection uses the capture's calendar date and earlier years.
pub(crate) fn on_this_day(photo: &Photo, today: NaiveDate) -> bool {
    use chrono::Datelike;
    photo.capture_time.is_some_and(|time| {
        let date = time.date();
        date.year() < today.year() && date.month() == today.month() && date.day() == today.day()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, default_label_names};

    const DAY: i64 = 86_400;
    /// A fixed "now" for the tests: 2026-10-05 12:00 UTC.
    const NOW: i64 = 1_791_201_600;

    fn rule(field: Field, op: Op, value: &str) -> Rule {
        Rule { field, op, value: value.into() }
    }

    fn holds(rule: &Rule, photo: &Photo) -> bool {
        rule.matches(photo, NOW, &default_label_names())
    }

    /// The backlog's example: edited in the last 7 days and rated 3 or more. A photo comes in
    /// and goes out as its rating and its edit date change, with nothing else told.
    #[test]
    fn edited_in_the_last_week_and_rated_three_or_more_follows_the_photo() {
        let names = default_label_names();
        let smart = Smart { match_all: true, rules: vec![rule(Field::EditDate, Op::InLast, "7"), rule(Field::Rating, Op::AtLeast, "3")] };
        let mut catalog = Catalog::sample();
        for photo in catalog.photos().iter().map(|p| p.id).collect::<Vec<_>>() {
            catalog.photo_mut(photo).edited_at = None;
        }
        let members = |catalog: &Catalog| -> Vec<usize> { catalog.photos().iter().filter(|p| smart.matches(p, NOW, &names)).map(|p| p.id).collect() };
        assert!(members(&catalog).is_empty(), "nothing has an edit date yet");
        {
            let photo = catalog.photo_mut(0);
            (photo.rating, photo.edited_at) = (3, Some(NOW - 2 * DAY));
        }
        {
            let photo = catalog.photo_mut(1);
            (photo.rating, photo.edited_at) = (5, Some(NOW - 8 * DAY));
        }
        {
            let photo = catalog.photo_mut(2);
            (photo.rating, photo.edited_at) = (2, Some(NOW - DAY));
        }
        assert_eq!(members(&catalog), [0], "edited two days ago with three stars; eight days is too long ago, two stars too few");
        catalog.photo_mut(2).rating = 4;
        assert_eq!(members(&catalog), [0, 2], "a star more and it is in");
        catalog.photo_mut(0).rating = 1;
        assert_eq!(members(&catalog), [2], "a rating lost and it is out");
        // A week later the same photo has aged out, with nothing done to it.
        assert!(!smart.matches(catalog.photo(2), NOW + 7 * DAY, &names));
        // Any one rule instead of all of them.
        let either = Smart { match_all: false, ..smart.clone() };
        let found: Vec<usize> = catalog.photos().iter().filter(|p| either.matches(p, NOW, &names)).map(|p| p.id).collect();
        assert!(found.contains(&0) && found.contains(&1) && found.contains(&2), "{found:?}");
        assert_eq!(smart.describe(), "Edit date is in the last 7 days and Rating is at least 3");
    }

    #[test]
    fn each_kind_of_field_is_compared_its_own_way() {
        let mut catalog = Catalog::sample();
        {
            let photo = catalog.photo_mut(0);
            photo.rating = 4;
            photo.flag = Flag::Picked;
            photo.label = "blue".into();
            photo.title = "Evening light".into();
            photo.keywords = vec!["landscape".into(), "sunset".into()];
            photo.edited_at = Some(NOW - 3 * DAY);
        }
        let photo = catalog.photo(0);
        // Numbers, read out of the way EXIF is written ("ƒ/8", "ISO 100", "24 mm").
        assert!(holds(&rule(Field::Rating, Op::AtLeast, "4"), photo) && !holds(&rule(Field::Rating, Op::AtLeast, "5"), photo));
        assert!(holds(&rule(Field::Rating, Op::Is, "4"), photo) && holds(&rule(Field::Rating, Op::IsNot, "3"), photo));
        assert!(holds(&rule(Field::Aperture, Op::AtMost, "8"), photo) && !holds(&rule(Field::Aperture, Op::AtMost, "5.6"), photo));
        assert!(holds(&rule(Field::Iso, Op::Is, "100"), photo) && holds(&rule(Field::FocalLength, Op::AtLeast, "24"), photo));
        // Choices.
        assert!(holds(&rule(Field::Flag, Op::Is, "picked"), photo) && holds(&rule(Field::Flag, Op::IsNot, "rejected"), photo));
        assert!(holds(&rule(Field::Label, Op::Is, "Blue"), photo), "by the catalog's name, any case");
        assert!(!holds(&rule(Field::Label, Op::Is, ""), photo) && holds(&rule(Field::Label, Op::Is, ""), catalog.photo(1)), "no label");
        // Text: each keyword on its own.
        assert!(holds(&rule(Field::Keywords, Op::Is, "sunset"), photo) && !holds(&rule(Field::Keywords, Op::Is, "sun"), photo));
        assert!(holds(&rule(Field::Keywords, Op::StartsWith, "sun"), photo) && holds(&rule(Field::Keywords, Op::DoesntContain, "ice"), photo));
        assert!(holds(&rule(Field::Title, Op::Contains, "LIGHT"), photo) && holds(&rule(Field::Caption, Op::IsEmpty, ""), photo));
        assert!(holds(&rule(Field::AnyText, Op::Contains, "24–70"), photo), "the lens is searchable text");
        assert!(holds(&rule(Field::FileType, Op::Is, "arw"), photo) && holds(&rule(Field::Folder, Op::Contains, "iceland"), photo));
        assert!(holds(&rule(Field::Filename, Op::EndsWith, ".arw"), photo) && holds(&rule(Field::Lens, Op::IsNotEmpty, ""), photo));
        // Truths.
        assert_eq!(holds(&rule(Field::HasEdits, Op::IsTrue, ""), photo), photo.is_edited());
        assert!(holds(&rule(Field::IsCopy, Op::IsFalse, ""), photo));
        // Dates: a span back from now, or a day on the calendar.
        assert!(holds(&rule(Field::EditDate, Op::InLast, "3"), photo) && !holds(&rule(Field::EditDate, Op::InLast, "2"), photo));
        assert!(holds(&rule(Field::EditDate, Op::NotInLast, "2"), photo));
        assert!(holds(&rule(Field::EditDate, Op::NotInLast, "30"), catalog.photo(5)) || catalog.photo(5).edited_at.is_some());
        assert!(holds(&rule(Field::CaptureDate, Op::After, "2026-09-01"), photo) && holds(&rule(Field::CaptureDate, Op::Before, "2026-12-01"), photo));
        assert!(!holds(&rule(Field::CaptureDate, Op::After, "2027-01-01"), photo) && !holds(&rule(Field::CaptureDate, Op::Is, "not a date"), photo));
    }

    #[test]
    fn rules_are_stored_and_read_back_and_described() {
        let names = default_label_names();
        let smart = Smart {
            match_all: false,
            rules: vec![
                rule(Field::Keywords, Op::Contains, "aurora"),
                rule(Field::CaptureDate, Op::After, "2026-01-01"),
                rule(Field::HasEdits, Op::IsFalse, ""),
                rule(Field::Label, Op::IsNot, ""),
            ],
        };
        assert_eq!(Smart::from_stored(&smart.to_stored()), Some(smart.clone()));
        assert_eq!(smart.describe(), "Keywords contains aurora or Capture date is after 2026-01-01 or Has no adjustments or Label is not none");
        // What catalogs stored before there were rules.
        let old = Smart::from_stored("five-stars").unwrap();
        let catalog = Catalog::sample();
        assert!(catalog.photos().iter().all(|p| old.matches(p, NOW, &names) == (p.rating == 5)));
        // A rule this build doesn't know is dropped; a comparison the field can't do is too.
        let odd = serde_json::json!({ "match": "all", "rules": [
            { "field": "rating", "op": "at-least", "value": "2" },
            { "field": "phase-of-the-moon", "op": "is", "value": "full" },
            { "field": "rating", "op": "contains", "value": "2" },
        ]});
        assert_eq!(Smart::from_json(&odd).unwrap().rules, [rule(Field::Rating, Op::AtLeast, "2")]);
        assert_eq!(Smart::from_stored("nonsense"), None);
        // No rules, no photos.
        assert!(!Smart { match_all: true, rules: Vec::new() }.matches(catalog.photo(0), NOW, &names));
        // Every field has a rule to start a row with, and it is one the field can do.
        for field in Field::ALL {
            let first = field.default_rule(&names);
            assert!(field.ops().contains(&first.op) && Field::from_id(field.id()) == Some(field));
            assert_eq!(first.op.takes_value(), field.kind() != Kind::Truth);
        }
    }
}
