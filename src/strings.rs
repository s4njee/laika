//! App-owned interface text that differs between the two English translations.
//! Identical strings keep their source wording. Catalog data never passes through this table.

use crate::region::UiLanguage;
use gpui_pre::{App, Global};

struct InterfaceLanguage(UiLanguage);
impl Global for InterfaceLanguage {}

pub(crate) fn language(cx: &App) -> UiLanguage {
    cx.try_global::<InterfaceLanguage>()
        .map_or(UiLanguage::Us, |language| language.0)
}

pub(crate) fn text<'a>(cx: &App, source: &'a str) -> &'a str {
    translated(language(cx), source)
}

pub(crate) fn translated(language: UiLanguage, source: &str) -> &str {
    let Some((_, uk, us)) = TABLE.iter().find(|(key, _, _)| *key == source) else {
        return source;
    };
    if language == UiLanguage::Uk { uk } else { us }
}

pub(crate) fn install(language: UiLanguage, cx: &mut App) -> bool {
    if cx
        .try_global::<InterfaceLanguage>()
        .is_some_and(|current| current.0 == language)
    {
        return false;
    }
    cx.set_global(InterfaceLanguage(language));
    #[cfg(target_os = "macos")]
    cx.set_menus(crate::menus::native_menus(cx));
    cx.refresh_windows();
    true
}

const TABLE: &[(&str, &str, &str)] = &[
    ("Color", "Colour", "Color"),
    ("Accent colour", "Accent colour", "Accent color"),
    ("Grid colour labels", "Grid colour labels", "Grid color labels"),
    ("Dark grey", "Dark grey", "Dark gray"),
    ("Mid grey", "Mid grey", "Mid gray"),
    ("Light grey", "Light grey", "Light gray"),
    ("Color mixer", "Colour mixer", "Color mixer"),
    ("Color grading", "Colour grading", "Color grading"),
    ("Color bands", "Colour bands", "Color bands"),
    ("Color wheel", "Colour wheel", "Color wheel"),
    ("Colour Label", "Colour Label", "Color Label"),
    ("Color Label", "Colour Label", "Color Label"),
    (
        "Color label names",
        "Colour label names",
        "Color label names",
    ),
    (
        "Name the five colors used to label photos in Library.",
        "Name the five colours used to label photos in Library.",
        "Name the five colors used to label photos in Library.",
    ),
    ("Colour space", "Colour space", "Color space"),
    ("Color space", "Colour space", "Color space"),
    ("Favourites", "Favourites", "Favorites"),
    ("Favorites", "Favourites", "Favorites"),
    ("Add to favourites", "Add to favourites", "Add to favorites"),
    (
        "Remove from favourites",
        "Remove from favourites",
        "Remove from favorites",
    ),
    ("Favorite profile", "Favourite profile", "Favorite profile"),
    (
        "Add or remove the profile from your favorites.",
        "Add or remove the profile from your favourites.",
        "Add or remove the profile from your favorites.",
    ),
    ("Centre", "Centre", "Center"),
    ("Grey", "Grey", "Gray"),
    (
        "A grey profile holds no colour, so nothing is marked as out of gamut.",
        "A grey profile holds no colour, so nothing is marked as out of gamut.",
        "A gray profile holds no color, so nothing is marked as out of gamut.",
    ),
    (
        "Choose color or black-and-white rendering.",
        "Choose colour or black-and-white rendering.",
        "Choose color or black-and-white rendering.",
    ),
    (
        "Sample a neutral area to correct the photo’s color cast.",
        "Sample a neutral area to correct the photo’s colour cast.",
        "Sample a neutral area to correct the photo’s color cast.",
    ),
    (
        "That part of the photo is grey: there's no colour to adjust",
        "That part of the photo is grey. There’s no colour to adjust.",
        "That part of the photo is gray. There’s no color to adjust.",
    ),
    (
        "Targeted adjustment: drag up or down on a colour in the photo",
        "Targeted adjustment: drag up or down on a colour in the photo",
        "Targeted adjustment: drag up or down on a color in the photo",
    ),
    (
        "Enable the saved individual color adjustments.",
        "Enable the saved individual colour adjustments.",
        "Enable the saved individual color adjustments.",
    ),
    (
        "Enable the saved color tints for each tonal range.",
        "Enable the saved colour tints for each tonal range.",
        "Enable the saved color tints for each tonal range.",
    ),
    (
        "Choose a color dimension, all sliders, or one band at a time.",
        "Choose a colour dimension, all sliders, or one band at a time.",
        "Choose a color dimension, all sliders, or one band at a time.",
    ),
    (
        "Choose the destination color profile to preview.",
        "Choose the destination colour profile to preview.",
        "Choose the destination color profile to preview.",
    ),
    (
        "Preview the contrast and color of the destination paper and ink.",
        "Preview the contrast and colour of the destination paper and ink.",
        "Preview the contrast and color of the destination paper and ink.",
    ),
    (
        "Reset Color Mixer",
        "Reset Colour Mixer",
        "Reset Color Mixer",
    ),
    (
        "Reset Color grading",
        "Reset Colour grading",
        "Reset Color grading",
    ),
    ("Metres", "Metres", "Meters"),
    (
        "Kilometres and metres",
        "Kilometres and metres",
        "Kilometers and meters",
    ),
];

impl crate::app::Laika {
    pub(crate) fn refresh_language(&mut self, cx: &mut gpui_pre::Context<Self>) {
        if install(self.prefs.language(), cx) {
            let color = text(cx, "Color");
            self.treatment
                .update(cx, |control, cx| control.set_item_label("color", color, cx));
            self.mixer
                .tabs
                .update(cx, |control, cx| control.set_item_label("color", color, cx));
        }
    }
}
