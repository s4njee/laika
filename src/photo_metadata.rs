//! Descriptive photo metadata used by the inspector, presets and XMP.

mod panel;
pub(crate) use panel::{MetadataPanel, View};

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::catalog::Photo;

/// Field label and catalog value, keyed by the owning plug-in ID.
pub(crate) type PluginFields = BTreeMap<String, (String, String)>;

pub(crate) fn read_plugin_fields(metadata: &Value) -> PluginFields {
    serde_json::from_value(metadata["$plugins"].clone()).unwrap_or_default()
}

impl Photo {
    pub(crate) fn catalog_metadata_json(&self) -> Value {
        let mut metadata = self.details.to_json();
        if !self.plugin_fields.is_empty() {
            metadata["$plugins"] = json!(self.plugin_fields);
        }
        if self.clip_edit != crate::video::Edit::default() {
            metadata["$clip"] = self.clip_edit.to_json();
        }
        metadata
    }

    pub(crate) fn capture_label(&self, region: crate::region::Region) -> String {
        self.capture_time.map_or_else(|| self.captured.clone(), |time| time.formatted(region))
    }
}

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    Description,
    Creator,
    Rights,
    Contact,
    Location,
    Workflow,
}

impl Category {
    pub(crate) const ALL: [Self; 6] = [
        Self::Description,
        Self::Creator,
        Self::Rights,
        Self::Contact,
        Self::Location,
        Self::Workflow,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Description => "Description",
            Self::Creator => "Creator",
            Self::Rights => "Rights",
            Self::Contact => "Creator contact",
            Self::Location => "Location shown",
            Self::Workflow => "Workflow",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Language,
    Creators,
    Contact,
}

macro_rules! fields {
    ($($id:ident => $category:ident, $label:literal, $key:literal, $kind:ident, $path:literal, $iim:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub(crate) enum Field { $($id),* }

        impl Field {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$id),*];
            pub(crate) fn category(self) -> Category { match self { $(Self::$id => Category::$category),* } }
            pub(crate) fn label(self) -> &'static str { match self { $(Self::$id => $label),* } }
            pub(crate) fn id(self) -> &'static str { match self { $(Self::$id => $key),* } }
            fn kind(self) -> Kind { match self { $(Self::$id => Kind::$kind),* } }
            fn path(self) -> &'static str { match self { $(Self::$id => $path),* } }
            pub(crate) fn iim(self) -> Option<u8> { match self { $(Self::$id => $iim),* } }
        }
    }
}

// IPTC Core field names and their legacy IIM dataset numbers where applicable.
fields! {
    Title => Description, "Title", "title", Language, "dc:title", Some(5);
    Caption => Description, "Caption", "caption", Language, "dc:description", Some(120);
    Headline => Description, "Headline", "headline", Text, "photoshop:Headline", Some(105);
    DescriptionWriter => Description, "Description writer", "description_writer", Text, "photoshop:CaptionWriter", Some(122);
    Creator => Creator, "Creator", "creator", Creators, "dc:creator", Some(80);
    CreatorJobTitle => Creator, "Creator job title", "creator_job_title", Text, "photoshop:AuthorsPosition", Some(85);
    Credit => Creator, "Credit line", "credit", Text, "photoshop:Credit", Some(110);
    Source => Creator, "Source", "source", Text, "photoshop:Source", Some(115);
    Copyright => Rights, "Copyright notice", "copyright", Language, "dc:rights", Some(116);
    RightsTerms => Rights, "Rights usage terms", "rights_terms", Language, "xmpRights:UsageTerms", None;
    RightsUrl => Rights, "Copyright information URL", "rights_url", Text, "xmpRights:WebStatement", None;
    Email => Contact, "Email", "contact_email", Contact, "CiEmailWork", None;
    Phone => Contact, "Phone", "contact_phone", Contact, "CiTelWork", None;
    Website => Contact, "Website", "contact_website", Contact, "CiUrlWork", None;
    Address => Contact, "Address", "contact_address", Contact, "CiAdrExtadr", None;
    ContactCity => Contact, "City", "contact_city", Contact, "CiAdrCity", None;
    ContactRegion => Contact, "State or province", "contact_region", Contact, "CiAdrRegion", None;
    PostalCode => Contact, "Postal code", "contact_postal_code", Contact, "CiAdrPcode", None;
    ContactCountry => Contact, "Country", "contact_country", Contact, "CiAdrCtry", None;
    Sublocation => Location, "Sublocation", "sublocation", Text, "Iptc4xmpCore:Location", Some(92);
    City => Location, "City", "city", Text, "photoshop:City", Some(90);
    Region => Location, "State or province", "region", Text, "photoshop:State", Some(95);
    Country => Location, "Country", "country", Text, "photoshop:Country", Some(101);
    CountryCode => Location, "Country code", "country_code", Text, "Iptc4xmpCore:CountryCode", Some(100);
    JobId => Workflow, "Job identifier", "job_id", Text, "photoshop:TransmissionReference", Some(103);
    Instructions => Workflow, "Instructions", "instructions", Text, "photoshop:Instructions", Some(40);
}

impl Field {
    pub(crate) fn multiline(self) -> bool {
        matches!(
            self,
            Self::Caption | Self::Creator | Self::RightsTerms | Self::Address | Self::Instructions
        )
    }

    pub(crate) fn on_photo(self, photo: &Photo) -> &str {
        match self {
            Self::Title => &photo.title,
            Self::Caption => &photo.caption,
            _ => photo.details.get(self).unwrap_or_default(),
        }
    }

    pub(crate) fn set_on_photo(self, photo: &mut Photo, value: String) {
        match self {
            Self::Title => photo.title = value,
            Self::Caption => photo.caption = value,
            _ => photo.details.insert(self, value),
        }
    }

    pub(crate) fn differs(self, photo: &Photo, value: &str) -> bool {
        match self {
            Self::Title | Self::Caption => self.on_photo(photo) != value,
            _ => photo.details.get(self) != Some(value),
        }
    }

    pub(crate) fn normalize(self, value: &str) -> String {
        value
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|&ch| {
                matches!(ch, '\n' | '\t') || ch >= ' ' && !matches!(ch, '\u{fffe}' | '\u{ffff}')
            })
            .collect()
    }
}

/// A missing field is untouched. An explicitly empty value clears the corresponding field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Values(BTreeMap<Field, String>);

impl Values {
    pub(crate) fn get(&self, field: Field) -> Option<&str> {
        self.0.get(&field).map(String::as_str)
    }

    pub(crate) fn insert(&mut self, field: Field, value: String) {
        self.0.insert(field, value);
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Field, &str)> {
        self.0.iter().map(|(&field, value)| (field, value.as_str()))
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(Field) -> bool) {
        self.0.retain(|&field, _| keep(field));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn apply(&self, photo: &mut Photo) {
        for (field, value) in self.iter() {
            field.set_on_photo(photo, value.into());
        }
    }

    pub(crate) fn changes(&self, photo: &Photo) -> bool {
        self.iter()
            .any(|(field, value)| field.differs(photo, value))
    }

    pub(crate) fn to_json(&self) -> Value {
        Value::Object(
            self.iter()
                .map(|(field, value)| (field.id().into(), json!(value)))
                .collect(),
        )
    }

    pub(crate) fn from_json(stored: &Value) -> Self {
        Self(
            Field::ALL
                .iter()
                .filter_map(|&field| Some((field, field.normalize(stored[field.id()].as_str()?))))
                .collect(),
        )
    }

    pub(crate) fn merge(&mut self, newer: &Self) {
        self.0.extend(newer.0.clone());
    }

    pub(crate) fn same_values(&self, other: &Self) -> bool {
        Field::ALL.iter().all(|&field| {
            let left = self.get(field).unwrap_or_default();
            let right = other.get(field).unwrap_or_default();
            if field == Field::Creator {
                creator_names(left).eq(creator_names(right))
            } else {
                left == right
            }
        })
    }
}

pub(crate) fn creator_names(value: &str) -> impl Iterator<Item = &str> {
    value.lines().map(str::trim).filter(|name| !name.is_empty())
}

pub(crate) type Presets = BTreeMap<String, Values>;

pub(crate) fn presets_from_json(stored: &Value) -> Presets {
    stored
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, json)| {
            let fields = Values::from_json(json);
            (!name.trim().is_empty() && !fields.is_empty()).then(|| (name.clone(), fields))
        })
        .collect()
}

pub(crate) fn presets_to_json(presets: &Presets) -> Value {
    Value::Object(
        presets
            .iter()
            .map(|(name, values)| (name.clone(), values.to_json()))
            .collect(),
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod xmp_fields {
    use super::*;
    use crate::imaging::encode::{MetadataOptions, MetadataScope};
    use crate::imaging::xmp::Xmp;

    const CONTACT: &str = "Iptc4xmpCore:CreatorContactInfo";

    impl Field {
        fn read_xmp(self, packet: &Xmp) -> Option<String> {
            let value = match self.kind() {
                Kind::Creators => packet
                    .list(self.path())
                    .map(|entries| entries.join("\n"))
                    .or_else(|| packet.get(self.path())),
                Kind::Contact => packet.get_struct_text(CONTACT, self.path()),
                _ => packet.get(self.path()),
            }?;
            Some(self.normalize(&value))
        }

        pub(crate) fn write_xmp(self, packet: &mut Xmp, value: &str) {
            match self.kind() {
                Kind::Language => packet.set_text(self.path(), value),
                Kind::Creators => packet.set_seq(
                    self.path(),
                    &creator_names(value).map(str::to_owned).collect::<Vec<_>>(),
                ),
                Kind::Contact => packet.set_struct_text(CONTACT, self.path(), value),
                Kind::Text => packet.set(self.path(), value),
            }
        }

        fn allows_export(self, options: &MetadataOptions) -> bool {
            if options.scope == MetadataScope::None {
                return false;
            }
            if options.scope == MetadataScope::CopyrightOnly {
                return self.category() == Category::Rights;
            }
            let personal = self.category() == Category::Contact
                || matches!(
                    self,
                    Self::Creator | Self::CreatorJobTitle | Self::DescriptionWriter
                );
            !(options.strip_personal && personal
                || options.strip_location && self.category() == Category::Location)
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn read_iim(self, doc: &mut Xmp, values: impl Iterator<Item = String>) {
            if doc.contains(self.path()) {
                return;
            }
            let mut values = values;
            if let Some(first) = values.next() {
                if self == Self::Creator {
                    let names = std::iter::once(first).chain(values).collect::<Vec<_>>();
                    doc.set_seq(self.path(), &names);
                } else {
                    self.write_xmp(doc, &first);
                }
            }
        }
    }

    impl Values {
        pub(crate) fn read_details(packet: &Xmp) -> Self {
            Self(
                Field::ALL
                    .iter()
                    .filter(|&&field| !matches!(field, Field::Title | Field::Caption))
                    .filter_map(|&field| Some((field, field.read_xmp(packet)?)))
                    .collect(),
            )
        }

        pub(crate) fn write_details(&self, current: &Xmp, target: &mut Xmp) {
            // A JPEG delta replaces the contact structure. Carry along its other contact fields.
            if self
                .iter()
                .any(|(field, _)| field.category() == Category::Contact)
            {
                for &field in Field::ALL
                    .iter()
                    .filter(|field| field.category() == Category::Contact)
                {
                    if self.get(field).is_none()
                        && let Some(value) = field.read_xmp(current)
                    {
                        field.write_xmp(target, &value);
                    }
                }
            }
            self.write_xmp(target);
        }

        pub(crate) fn write_xmp(&self, target: &mut Xmp) {
            for (field, value) in self.iter() {
                field.write_xmp(target, value);
            }
        }

        pub(crate) fn for_export(&self, source: &Xmp, options: &MetadataOptions) -> Self {
            let mut fields = Self::read_details(source);
            fields.merge(self);
            fields.0.retain(|&field, _| field.allows_export(options));
            fields
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::imaging::encode::{
        self, CatalogFields, Encoding, Format, MetadataOptions, MetadataScope,
    };
    use crate::imaging::output::{ColorSpace, Rgb16};

    #[test]
    fn descriptive_iptc_round_trips_in_jpeg_png_and_tiff_and_preserves_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = image::RgbImage::from_pixel(10, 8, image::Rgb([120_u8; 3]));
        for extension in ["jpg", "png", "tif"] {
            let path = dir.path().join(format!("photo.{extension}"));
            pixels.save(&path).unwrap();
            let mut details = Values::default();
            for (field, value) in [
                (Field::Copyright, "© Glacier Studio"),
                (Field::Creator, "Ása Jónsdóttir\nSam Lee"),
                (Field::Email, "studio@example.com"),
                (Field::Phone, "+1 555 0100"),
                (Field::City, "Reykjavík"),
                (Field::RightsTerms, "Contact before publishing."),
            ] {
                details.insert(field, value.into());
            }
            let first = crate::metadata::Managed {
                title: "Lagoon".into(),
                details,
                aspect: 1.25,
                ..Default::default()
            };
            crate::metadata::write(&path, &first, None)
                .unwrap_or_else(|e| panic!("{extension}: {e}"));
            let (back, _) = crate::metadata::read(&path, None).unwrap();
            assert!(
                first.details.same_values(&back.details),
                "{extension}: {:?}",
                back.details
            );
            let mut update = Values::default();
            update.insert(Field::Email, String::new());
            update.insert(Field::Copyright, String::new());
            let second = crate::metadata::Managed {
                details: update,
                ..first.clone()
            };
            crate::metadata::write(&path, &second, None)
                .unwrap_or_else(|e| panic!("{extension}: {e}"));
            let (back, _) = crate::metadata::read(&path, None).unwrap();
            assert_eq!(
                back.details.get(Field::Email).unwrap_or_default(),
                "",
                "{extension}"
            );
            assert_eq!(
                back.details.get(Field::Copyright).unwrap_or_default(),
                "",
                "{extension}"
            );
            assert_eq!(
                back.details.get(Field::Phone),
                Some("+1 555 0100"),
                "{extension}"
            );
            assert_eq!(
                back.details.get(Field::Creator),
                Some("Ása Jónsdóttir\nSam Lee"),
                "{extension}"
            );
        }
    }

    #[test]
    fn photo_exports_use_catalog_overrides_and_respect_privacy_filters() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = Rgb16::from_pixel(10, 8, image::Rgb([25_000; 3]));
        let mut details = Values::default();
        details.insert(Field::Copyright, "© Glacier Studio".into());
        details.insert(Field::Creator, "Ása Jónsdóttir".into());
        details.insert(Field::Email, "studio@example.com".into());
        details.insert(Field::City, "Reykjavík".into());
        for format in [Format::Jpeg, Format::Png, Format::Tiff, Format::WebP] {
            let path = dir.path().join(format!("export.{}", format.extension()));
            let mut encoding = Encoding {
                format,
                quality: 0.9,
                lossless: false,
                sixteen_bit: false,
                space: ColorSpace::Srgb,
                source: None,
                metadata: MetadataOptions {
                    scope: MetadataScope::All,
                    strip_location: false,
                    strip_personal: false,
                },
                fields: CatalogFields {
                    details: details.clone(),
                    ..Default::default()
                },
            };
            std::fs::write(&path, encode::encode(&pixels, &encoding).unwrap()).unwrap();
            let packet = crate::metadata::read_packet(&path).unwrap();
            assert!(
                Values::read_details(&packet).same_values(&details),
                "{format:?}"
            );
            encoding.metadata.strip_personal = true;
            encoding.metadata.strip_location = true;
            std::fs::write(&path, encode::encode(&pixels, &encoding).unwrap()).unwrap();
            let stripped = Values::read_details(&crate::metadata::read_packet(&path).unwrap());
            assert_eq!(
                stripped.get(Field::Copyright),
                Some("© Glacier Studio"),
                "{format:?}"
            );
            assert!(
                [Field::City, Field::Creator, Field::Email]
                    .into_iter()
                    .all(|field| stripped.get(field).is_none()),
                "{format:?}: {stripped:?}"
            );
        }
    }
}
