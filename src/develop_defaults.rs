//! Repeatable Develop starting points and the import-time adjustments built on top of them.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::{
    catalog::{Exif, Origin, Photo},
    imaging::{Param, Prepared, Settings, develop::auto_tone_adjustments, lens, profile},
    presets::DevelopPreset,
    region::choices,
    settings::{AUTO_TONE_IMPORT, DEVELOP_DEFAULTS, HISTORY_LIMIT, MATCH_IMPORT_LENS},
};

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipe {
    pub(crate) profile: &'static str,
    pub(crate) lens: bool,
    pub(crate) sharpening: f32,
    pub(crate) luminance: f32,
    pub(crate) color: f32,
    /// A copy of a saved or captured preset, so defaults survive a rename or deletion.
    pub(crate) preset: Option<DevelopPreset>,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            profile: profile::DEFAULT,
            lens: false,
            sharpening: Param::SharpenAmount.default_value(),
            luminance: Param::NoiseLuminance.default_value(),
            color: Param::NoiseColor.default_value(),
            preset: None,
        }
    }
}

impl Recipe {
    pub(crate) fn apply(&self, as_shot: Option<(f32, f32)>) -> Settings {
        let mut settings = Settings::default();
        if let Some(preset) = &self.preset {
            settings = preset.apply(&settings, as_shot);
            if let Some(lens) = preset.lens {
                settings.lens.on = lens.on;
            }
        } else {
            settings.profile = self.profile;
            settings.lens.profile = self.lens;
            settings.set(Param::SharpenAmount, self.sharpening);
            settings.set(Param::NoiseLuminance, self.luminance);
            settings.set(Param::NoiseColor, self.color);
        }
        settings
    }

    fn encode(&self) -> Value {
        json!({
            "profile": self.profile, "lens": self.lens, "sharpening": self.sharpening,
            "luminance": self.luminance, "color": self.color,
            "preset": self.preset.as_ref().map(DevelopPreset::to_json),
        })
    }

    fn decode(value: &Value) -> Option<Self> {
        let name = value["profile"].as_str()?;
        let profile = profile::PROFILES.iter().find(|info| info.id == name)?.id;
        let number = |key: &str, param: Param| {
            let (min, max, _) = param.range();
            value[key]
                .as_f64()
                .filter(|x| (min..=max).contains(x))
                .map(|x| x as f32)
        };
        Some(Self {
            profile,
            lens: value["lens"].as_bool()?,
            sharpening: number("sharpening", Param::SharpenAmount)?,
            luminance: number("luminance", Param::NoiseLuminance)?,
            color: number("color", Param::NoiseColor)?,
            preset: match &value["preset"] {
                Value::Null => None,
                value => Some(DevelopPreset::from_json(value)?),
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CameraRule {
    pub(crate) camera: String,
    pub(crate) iso: Option<(u32, u32)>,
}

impl CameraRule {
    pub(crate) fn new(camera: &str, iso: Option<(u32, u32)>) -> Option<Self> {
        let camera = camera.split_whitespace().collect::<Vec<_>>().join(" ");
        if camera.is_empty() || iso.is_some_and(|(lo, hi)| lo == 0 || lo > hi) {
            return None;
        }
        Some(Self { camera, iso })
    }

    fn same_camera(&self, name: &str) -> bool {
        self.camera
            .split_whitespace()
            .zip(name.split_whitespace())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
            && self.camera.split_whitespace().count() == name.split_whitespace().count()
    }

    pub(crate) fn label(&self) -> String {
        self.iso.map_or_else(
            || self.camera.clone(),
            |(lo, hi)| format!("{} · ISO {lo}–{hi}", self.camera),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DevelopDefaults {
    pub(crate) global: Recipe,
    pub(crate) cameras: Vec<(CameraRule, Recipe)>,
}

impl DevelopDefaults {
    pub(crate) fn recipe(&self, camera: &str, iso: Option<u32>) -> &Recipe {
        let same = || {
            self.cameras
                .iter()
                .filter(|(rule, _)| rule.same_camera(camera))
        };
        same()
            .find(|(rule, _)| {
                iso.zip(rule.iso)
                    .is_some_and(|(iso, (lo, hi))| (lo..=hi).contains(&iso))
            })
            .or_else(|| same().find(|(rule, _)| rule.iso.is_none()))
            .map_or(&self.global, |(_, recipe)| recipe)
    }

    pub(crate) fn for_photo(&self, photo: &Photo) -> Settings {
        self.recipe(&photo.exif.camera, iso(&photo.exif))
            .apply(photo.as_shot)
    }

    pub(crate) fn insert(&mut self, rule: CameraRule, recipe: Recipe) -> Result<(), &'static str> {
        if self.cameras.iter().any(|(existing, _)| {
            existing.same_camera(&rule.camera)
                && match (existing.iso, rule.iso) {
                    (None, None) => true,
                    (Some((a, b)), Some((c, d))) => a <= d && c <= b,
                    _ => false,
                }
        }) {
            return Err("An existing rule for this camera overlaps that ISO range.");
        }
        self.cameras.push((rule, recipe));
        Ok(())
    }

    pub(crate) fn encode(&self) -> Value {
        json!({
            "global": self.global.encode(),
            "cameras": self.cameras.iter().map(|(rule, recipe)| json!({
                "camera": rule.camera, "iso": rule.iso, "recipe": recipe.encode(),
            })).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn decode(value: &Value) -> Option<Self> {
        let mut defaults = Self {
            global: Recipe::decode(&value["global"])?,
            cameras: Vec::new(),
        };
        for item in value["cameras"].as_array()? {
            let iso = match &item["iso"] {
                Value::Null => None,
                Value::Array(values) => {
                    let [lo, hi] = values.as_slice() else {
                        return None;
                    };
                    Some((lo.as_u64()?.try_into().ok()?, hi.as_u64()?.try_into().ok()?))
                }
                _ => return None,
            };
            let rule = CameraRule::new(item["camera"].as_str()?, iso)?;
            defaults
                .insert(rule, Recipe::decode(&item["recipe"])?)
                .ok()?;
        }
        Some(defaults)
    }
}

fn iso(exif: &Exif) -> Option<u32> {
    exif.iso
        .trim()
        .strip_prefix("ISO ")
        .unwrap_or(exif.iso.trim())
        .parse()
        .ok()
}

#[derive(Clone, Copy)]
pub(crate) struct StartingEdit {
    pub(crate) settings: Settings,
    pub(crate) configured: bool,
    pub(crate) auto_toned: bool,
}

#[derive(Clone)]
pub(crate) struct ImportDevelop {
    defaults: DevelopDefaults,
    auto_tone: bool,
    match_lens: bool,
    history: usize,
}

type AutoTone = [(Param, f32); 7];

pub(crate) struct PreparedImport {
    pub(crate) treatment: ImportDevelop,
    pub(crate) tone: Vec<Option<AutoTone>>,
}

fn analyze_tone(origin: &Origin) -> Option<AutoTone> {
    let source = crate::catalog::load_source(origin, Some(640)).ok()?;
    Some(auto_tone_adjustments(&Prepared::new(std::sync::Arc::new(
        source,
    ))))
}

impl ImportDevelop {
    pub(crate) fn new(app: &crate::app::Laika) -> Self {
        Self::from_prefs(&app.catalog.settings.resolve(&app.prefs))
    }

    pub(crate) fn from_prefs(prefs: &crate::settings::Prefs) -> Self {
        Self {
            defaults: prefs.get(&DEVELOP_DEFAULTS).clone(),
            auto_tone: prefs.value(&AUTO_TONE_IMPORT),
            match_lens: prefs.value(&MATCH_IMPORT_LENS),
            history: prefs.value(&HISTORY_LIMIT) as usize,
        }
    }

    pub(crate) fn history_limit(&self) -> usize {
        self.history
    }

    pub(crate) fn starting_edit(
        &self,
        exif: &Exif,
        white: Option<(f32, f32)>,
        tone: Option<&AutoTone>,
    ) -> StartingEdit {
        let recipe = self.defaults.recipe(&exif.camera, iso(exif));
        let mut settings = recipe.apply(white);
        if exif.video.is_none() {
            if self.match_lens && lens::recognizes_exif(&exif.camera, &exif.lens) {
                settings.lens.on = true;
                settings.lens.profile = true;
                settings.lens.lens = 0;
            }
            if let Some(tone) = tone {
                settings = settings.with(tone);
            }
        }
        StartingEdit {
            configured: *recipe != Recipe::default() || !settings.is_default(),
            settings,
            auto_toned: tone.is_some(),
        }
    }

    pub(crate) fn prepare_files(
        self,
        report: &mut crate::ingest::Report,
        cancel: &AtomicBool,
        mut preview: impl FnMut(usize, &crate::ingest::Imported),
    ) {
        let mut tone = Vec::new();
        for (index, file) in report.imported.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            preview(index, file);
            if self.auto_tone {
                let edited = file
                    .info
                    .xmp
                    .as_ref()
                    .is_some_and(|xmp| !xmp.settings.is_default());
                let analysis = if edited || file.info.exif.video.is_some() {
                    None
                } else {
                    analyze_tone(&Origin::File {
                        path: file.path.clone(),
                    })
                };
                tone.push(analysis);
            }
        }
        report.develop = Some(PreparedImport {
            treatment: self,
            tone,
        });
    }

    pub(crate) fn initialize_photo(&self, photo: &mut Photo) {
        photo.history_limit = self.history;
        if photo.exif.video.is_some() || !photo.settings.is_default() {
            return;
        }
        let tone = self
            .auto_tone
            .then(|| analyze_tone(&photo.origin))
            .flatten();
        let start = self.starting_edit(&photo.exif, photo.as_shot, tone.as_ref());
        start.apply_to(photo);
    }
}

impl StartingEdit {
    pub(crate) fn apply_to(self, photo: &mut Photo) {
        if !SUPPORTED || photo.exif.video.is_some() {
            return;
        }
        if self.configured {
            photo.settings = self.settings;
            photo.record(
                "develop-default-import",
                "Default settings",
                if self.auto_toned {
                    "Auto Tone on import"
                } else {
                    ""
                },
            );
            photo.edited_at = None;
        } else if let Some(entry) = photo.history.first_mut() {
            entry.label = "Default settings".into();
        }
    }
}

choices!(FineDrag {
    Shift => ("shift", "Shift"),
    Alt => ("alt", "Alt / Option"),
    Control => ("control", "Control"),
    Primary => ("primary", "Command / Ctrl"),
    Disabled => ("none", "None"),
});

choices!(ZoomTarget {
    Last => ("last", "Last used ratio"),
    Fill => ("fill", "Fill"),
    One => ("one", "1:1"),
    Two => ("two", "2:1"),
    Four => ("four", "4:1"),
});

impl ZoomTarget {
    pub(crate) fn zoom(self, last: u8) -> crate::app::Zoom {
        use crate::app::Zoom;
        match self {
            Self::Last => Zoom::Ratio(last),
            Self::Fill => Zoom::Fill,
            Self::One => Zoom::Ratio(1),
            Self::Two => Zoom::Ratio(2),
            Self::Four => Zoom::Ratio(4),
        }
    }
}

choices!(OverlayColor {
    Red => ("red", "Red"),
    Blue => ("blue", "Blue"),
    Green => ("green", "Green"),
    Yellow => ("yellow", "Yellow"),
    Magenta => ("magenta", "Magenta"),
    Cyan => ("cyan", "Cyan"),
    White => ("white", "White"),
});

impl OverlayColor {
    pub(crate) fn rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [255, 0, 0],
            Self::Blue => [0, 0, 255],
            Self::Green => [0, 255, 0],
            Self::Yellow => [255, 255, 0],
            Self::Magenta => [255, 0, 255],
            Self::Cyan => [0, 255, 255],
            Self::White => [255, 255, 255],
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Viewing {
    clipping: (OverlayColor, OverlayColor),
    gamut_warning: OverlayColor,
    mask: (OverlayColor, u32),
    comparison: crate::before_after::Mode,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Viewing {
    pub(crate) fn new(prefs: &crate::settings::Prefs) -> Self {
        use crate::settings::*;
        Self {
            clipping: (
                prefs.value(&SHADOW_CLIP_COLOR),
                prefs.value(&HIGHLIGHT_CLIP_COLOR),
            ),
            mask: (prefs.value(&MASK_COLOR), prefs.value(&MASK_OPACITY)),
            comparison: prefs.value(&COMPARISON_MODE),
            gamut_warning: prefs.value(&GAMUT_WARNING_COLOR),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl crate::app::Laika {
    pub(crate) fn refresh_develop_view(
        &mut self,
        old: Option<Viewing>,
        cx: &mut gpui_pre::Context<Self>,
    ) {
        let viewing = Viewing::new(&self.prefs);
        if old == Some(viewing) {
            return;
        }
        let mut repaint = self.proof.on && self.proof.warn
            && old.is_none_or(|old| old.gamut_warning != viewing.gamut_warning);
        if old.is_none_or(|old| old.clipping != viewing.clipping) {
            repaint |= self.clip_overlay.any();
            self.clip_overlay.shadow_color = viewing.clipping.0.rgb();
            self.clip_overlay.highlight_color = viewing.clipping.1.rgb();
            self.sync_histogram(cx);
        }
        if old.is_none_or(|old| old.mask != viewing.mask) {
            self.masking.overlay_colour = crate::masking::OVERLAYS
                .iter()
                .position(|(id, ..)| *id == viewing.mask.0.id())
                .unwrap_or(0);
            self.masking.overlay_opacity = viewing.mask.1 as f32;
            if self.masking.on {
                self.sync_mask_controls(cx);
                repaint |= self.masking.overlay;
            }
        }
        if self.before_after_uses_default && self.before_after.mode() != viewing.comparison {
            self.before_after.set_mode(viewing.comparison);
            repaint |= self.before;
        }
        if repaint {
            self.request_develop(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_match_the_camera_and_most_specific_iso_range() {
        let mut defaults = DevelopDefaults::default();
        defaults.global.profile = "portrait";
        let camera = CameraRule::new(" Nikon  D70s ", None).unwrap();
        let iso = CameraRule::new("NIKON D70s", Some((400, 800))).unwrap();
        defaults
            .insert(
                camera,
                Recipe {
                    profile: "neutral",
                    ..Recipe::default()
                },
            )
            .unwrap();
        defaults
            .insert(
                iso,
                Recipe {
                    profile: "vivid",
                    ..Recipe::default()
                },
            )
            .unwrap();
        let overlapping = CameraRule::new("Nikon D70s", Some((800, 900))).unwrap();
        assert!(defaults.insert(overlapping, Recipe::default()).is_err());
        assert!(CameraRule::new("Nikon D70s", Some((0, 99))).is_none());

        let stored =
            DevelopDefaults::decode(&defaults.encode()).expect("read back saved camera rules");
        assert_eq!(stored, defaults);
        for iso in [400, 800] {
            assert_eq!(stored.recipe("nikon d70S", Some(iso)).profile, "vivid");
        }
        for iso in [None, Some(399), Some(801)] {
            assert_eq!(stored.recipe("Nikon   D70s", iso).profile, "neutral");
        }
        assert_eq!(stored.recipe("Nikon D70", Some(400)).profile, "portrait");
    }

    #[test]
    fn captured_recipes_keep_their_profile_detail_and_lens_settings() {
        let mut settings = Settings::default();
        settings.profile = "neutral";
        settings.lens.on = false;
        settings.lens.profile = true;
        settings.set(Param::SharpenAmount, 65.0);
        settings.set(Param::NoiseLuminance, 30.0);
        settings.set(Param::NoiseColor, 50.0);
        let mut preset = DevelopPreset::capture(
            "My defaults",
            crate::presets::USER_FOLDER,
            &settings,
            None,
            &crate::presets::PRESET_GROUPS,
        );
        preset.id = "my-defaults".into();
        let recipe = Recipe {
            preset: Some(preset),
            ..Recipe::default()
        };
        assert_eq!(
            Recipe::decode(&recipe.encode()).unwrap().apply(None),
            settings
        );
    }

    #[test]
    fn matched_lens_is_only_added_for_a_recognised_lens_on_import() {
        let treatment = ImportDevelop {
            defaults: DevelopDefaults::default(),
            auto_tone: false,
            match_lens: true,
            history: 0,
        };
        let mut exif = Exif {
            camera: "Canon EOS 5D Mark III".into(),
            lens: "Canon EF 50mm f/1.8 STM".into(),
            ..Exif::default()
        };
        let matched = treatment.starting_edit(&exif, None, None);
        assert!(matched.settings.lens.profile);
        exif.lens = "Unknown lens".into();
        assert!(
            !treatment
                .starting_edit(&exif, None, None)
                .settings
                .lens
                .profile
        );
        assert!(
            !treatment
                .defaults
                .recipe(&exif.camera, None)
                .apply(None)
                .lens
                .profile
        );
    }
}
