//! Catalog defaults used for metadata writes, reads, and import.

use crate::{metadata::Store, region::choices, settings::*};
use std::path::Path;

choices!(Placement {
    Automatic => ("automatic", "Automatic"),
    Embedded => ("embedded", "Embedded"),
    Sidecar => ("sidecar", "Sidecar"),
});

choices!(KeywordStyle {
    Leaf => ("leaf", "Leaf name"),
    Pipe => ("pipe", "Pipe (|)"),
    Slash => ("slash", "Slash (/)"),
    Chevron => ("chevron", "Chevron ( > )"),
});

impl Default for KeywordStyle {
    fn default() -> Self {
        Self::Leaf
    }
}

impl KeywordStyle {
    pub(crate) fn term(self, path: &str) -> String {
        match self {
            Self::Leaf => crate::keywords::leaf(path).to_owned(),
            Self::Pipe => path.into(),
            Self::Slash => path.replace('|', "/"),
            Self::Chevron => path.replace('|', " > "),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeywordOptions {
    pub(crate) style: KeywordStyle,
    pub(crate) parents: bool,
    pub(crate) synonyms: bool,
}

impl Default for KeywordOptions {
    fn default() -> Self {
        Self {
            style: KeywordStyle::Leaf,
            parents: false,
            synonyms: false,
        }
    }
}

impl KeywordOptions {
    pub(crate) fn for_app(app: &crate::app::Laika) -> Self {
        Self::from_catalog(&app.catalog, &app.prefs)
    }

    pub(crate) fn from_catalog(catalog: &crate::catalog::Catalog, prefs: &Prefs) -> Self {
        Self {
            style: catalog.settings.value(prefs, &XMP_KEYWORD_STYLE),
            parents: catalog.settings.value(prefs, &XMP_PARENT_KEYWORDS),
            synonyms: catalog.settings.value(prefs, &XMP_SYNONYMS),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WritePolicy {
    pub(crate) develop: bool,
    pub(crate) ratings: bool,
    pub(crate) keywords: bool,
    pub(crate) location: bool,
    pub(crate) embed_capture: bool,
    pub(crate) keyword_style: KeywordStyle,
    pub(crate) jpeg: Placement,
    pub(crate) tiff: Placement,
    pub(crate) png: Placement,
    pub(crate) dng: Placement,
}

impl Default for WritePolicy {
    fn default() -> Self {
        Self {
            develop: true,
            ratings: true,
            keywords: true,
            location: true,
            embed_capture: false,
            keyword_style: KeywordStyle::Leaf,
            jpeg: Placement::Automatic,
            tiff: Placement::Automatic,
            png: Placement::Automatic,
            dng: Placement::Automatic,
        }
    }
}

impl WritePolicy {
    pub(crate) fn for_app(app: &crate::app::Laika) -> Self {
        Self::from_catalog(&app.catalog, &app.prefs)
    }

    pub(crate) fn from_catalog(catalog: &crate::catalog::Catalog, prefs: &Prefs) -> Self {
        Self {
            develop: catalog.settings.value(prefs, &XMP_DEVELOP),
            ratings: catalog.settings.value(prefs, &XMP_RATINGS),
            keywords: catalog.settings.value(prefs, &XMP_KEYWORDS),
            location: catalog.settings.value(prefs, &XMP_LOCATION),
            embed_capture: catalog.settings.value(prefs, &XMP_EMBED_CAPTURE),
            keyword_style: catalog.settings.value(prefs, &XMP_KEYWORD_STYLE),
            jpeg: catalog.settings.value(prefs, &XMP_JPEG),
            tiff: catalog.settings.value(prefs, &XMP_TIFF),
            png: catalog.settings.value(prefs, &XMP_PNG),
            dng: catalog.settings.value(prefs, &XMP_DNG),
        }
    }


    pub(crate) fn placement(self, path: &Path) -> Placement {
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if ext.eq_ignore_ascii_case("dng") {
            return self.dng;
        }
        match crate::metadata::store_for(path) {
            Store::Jpeg => self.jpeg,
            Store::Png => self.png,
            Store::Tiff => self.tiff,
            Store::Sidecar(_) => Placement::Sidecar,
        }
    }

    pub(crate) fn store(self, path: &Path) -> Store {
        if self.placement(path) == Placement::Sidecar {
            Store::Sidecar(crate::metadata::sidecar_path(path))
        } else {
            crate::metadata::store_for(path)
        }
    }

    pub(crate) fn can_embed_capture(self, path: &Path) -> bool {
        self.embed_capture && !matches!(crate::metadata::store_for(path), Store::Sidecar(_))
    }
}

/// Rights defaults fill missing fields. File metadata and an explicit preset retain precedence.
#[derive(Clone, Default)]
pub(crate) struct ImportCredit {
    creator: Option<String>,
    copyright: Option<String>,
}

impl ImportCredit {
    pub(crate) fn for_app(app: &crate::app::Laika) -> Self {
        Self {
            creator: app.catalog_setting(&IMPORT_CREATOR),
            copyright: app.catalog_setting(&IMPORT_COPYRIGHT),
        }
    }

    pub(crate) fn from_prefs(prefs: &Prefs) -> Self {
        Self {
            creator: prefs.get(&IMPORT_CREATOR).clone(),
            copyright: prefs.get(&IMPORT_COPYRIGHT).clone(),
        }
    }

    pub(crate) fn apply(&self, photo: &mut crate::catalog::Photo) -> bool {
        use crate::photo_metadata::Field;
        let mut changed = false;
        for (field, default) in [
            (Field::Creator, &self.creator),
            (Field::Copyright, &self.copyright),
        ] {
            if let Some(value) = default
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                && photo
                    .details
                    .get(field)
                    .is_none_or(|value| value.trim().is_empty())
            {
                photo.details.insert(field, value.to_owned());
                changed = true;
            }
        }
        changed
    }
}
