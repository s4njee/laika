//! Contextual guidance for the Develop workspace.

use crate::settings::{DEVELOP_HINTS};
use gpui_pre::{AnyElement, Context, Div, Entity, FontWeight, Subscription, WeakEntity, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::tooltip::Tooltip;

use crate::app::{Laika, Module};
use crate::imaging::Param;
use crate::shortcuts::Command;
use crate::ui;

pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));
pub const ACTIVATE: &str = "Return or Space";
pub const CHOOSE: &str = "Return or Space to open · Arrow keys to choose";
pub const SLIDER: &str = "← / → to adjust · R to reset";

pub fn sync_binding(cx: &gpui_pre::App) -> String {
    let modifier = if cfg!(target_os = "macos") { "Command" } else { "Ctrl" };
    let hint = format!("{modifier}-click for Auto Sync");
    let key = Command::SyncSettings.label(cx);
    if key.is_empty() { hint } else { format!("{key} · {hint}") }
}

pub fn text(name: &str, description: &str, binding: impl AsRef<str>) -> String {
    let binding = binding.as_ref();
    if !SUPPORTED {
        format!("{name}  {binding}").trim_end().to_owned()
    } else if binding.is_empty() {
        format!("{name}\n{description}")
    } else {
        format!("{name}\n{description}\n{binding}")
    }
}

pub fn tip(id: &str, name: &str, description: &str, binding: impl AsRef<str>, child: impl IntoElement) -> Tooltip {
    Tooltip::new(text(name, description, binding), child)
        .id(ui::id(id))
        .disabled(!SUPPORTED)
}

pub fn segment(item: mkit::segmented_control::Item, name: &str, description: &str) -> mkit::segmented_control::Item {
    if SUPPORTED {
        item.tooltip(text(name, description, "← / → to choose"))
    } else {
        item
    }
}

pub trait ControlHelp: IntoElement + Sized {
    fn help(self, id: &str, name: &str, description: &str, binding: impl AsRef<str>) -> Tooltip {
        tip(id, name, description, binding, self)
    }
}

impl<E: IntoElement> ControlHelp for E {}

pub fn slider_tip(param: Param, name: &str, child: impl IntoElement) -> Tooltip {
    let description = match param {
        Param::Temp => "Warm or cool the photo.",
        Param::Tint => "Shift white balance between green and magenta.",
        Param::Exposure => "Brighten or darken the whole photo.",
        Param::Contrast => "Change the difference between light and dark tones.",
        Param::Highlights | Param::CurveHighlights => "Lighten or darken the brightest details.",
        Param::Shadows | Param::CurveShadows => "Lighten or darken details in the shadows.",
        Param::Whites => "Set how bright the whitest tones become.",
        Param::Blacks => "Set how dark the blackest tones become.",
        Param::CurveLights => "Lighten or darken the lighter midtones.",
        Param::CurveDarks => "Lighten or darken the darker midtones.",
        Param::Texture => "Change the contrast of fine texture.",
        Param::Clarity => "Change midtone contrast to emphasize or soften edges.",
        Param::Dehaze => "Cut through haze or add a softer haze.",
        Param::Vibrance => "Change saturation more strongly in quieter colors.",
        Param::Saturation => "Change the strength of all colors.",
        Param::Mix(mix, _) => match mix {
            crate::imaging::mixer::Mix::Hue => "Shift this color toward neighboring colors.",
            crate::imaging::mixer::Mix::Saturation => "Change the strength of this color.",
            crate::imaging::mixer::Mix::Luminance => "Brighten or darken this color.",
            crate::imaging::mixer::Mix::Grey => "Change how light this original color looks in black and white.",
        },
        Param::Grade(_, part) => match part {
            crate::imaging::grading::Part::Hue => "Choose a tint for this tonal range.",
            crate::imaging::grading::Part::Saturation => "Change the strength of this tint.",
            crate::imaging::grading::Part::Luminance => "Brighten or darken this tonal range.",
        },
        Param::GradeBlending => "Change how far neighboring tonal ranges overlap.",
        Param::GradeBalance => "Shift the grade toward shadows or highlights.",
        Param::SharpenAmount => "Change how strongly edges are sharpened.",
        Param::SharpenRadius => "Change the width of the edges being sharpened.",
        Param::SharpenDetail => "Control how much fine texture is sharpened.",
        Param::SharpenMasking => "Restrict sharpening to stronger edges.",
        Param::NoiseLuminance => "Reduce grain-like brightness noise.",
        Param::NoiseLuminanceDetail => "Preserve small details while reducing brightness noise.",
        Param::NoiseLuminanceContrast => "Preserve local contrast while reducing brightness noise.",
        Param::NoiseColor => "Reduce colored noise speckles.",
        Param::NoiseColorDetail => "Preserve thin color edges during noise reduction.",
        Param::NoiseColorSmoothness => "Smooth larger patches of color noise.",
        Param::LensProfileDistortion => "Change the strength of the profile’s distortion correction.",
        Param::LensProfileVignetting => "Change how much the profile brightens dark corners.",
        Param::LensDistortion => "Correct bowed lines by hand.",
        Param::LensVignetting => "Lighten or darken the corners before cropping.",
        Param::LensVignettingMidpoint => "Change how far the lens vignette reaches inward.",
        Param::DefringePurple => "Reduce purple halos along contrast edges.",
        Param::DefringeGreen => "Reduce green halos along contrast edges.",
        Param::PerspVertical => "Correct converging vertical lines.",
        Param::PerspHorizontal => "Correct sideways perspective.",
        Param::PerspRotate => "Rotate the photo after the perspective correction.",
        Param::PerspAspect => "Change the proportions of the corrected image.",
        Param::PerspScale => "Enlarge or shrink the corrected image.",
        Param::PerspX => "Move the corrected image horizontally.",
        Param::PerspY => "Move the corrected image vertically.",
        Param::ProfileAmount => "Change the strength of the selected profile.",
        Param::Vignette => "Lighten or darken the corners of the crop.",
        Param::VignetteMidpoint => "Move the vignette farther into the photo or toward the corners.",
        Param::VignetteRoundness => "Change the shape of the vignette.",
        Param::VignetteFeather => "Soften the edge of the vignette.",
        Param::VignetteHighlights => "Preserve bright highlights inside the vignette.",
        Param::GrainAmount => "Change how much grain is added.",
        Param::GrainSize => "Change the size of the added grain.",
        Param::GrainRoughness => "Change the variation in the added grain.",
        Param::CalShadowTint => "Shift the shadow tint between green and magenta.",
        Param::CalRedHue | Param::CalGreenHue | Param::CalBlueHue => "Shift this camera primary and the colors that use it.",
        Param::CalRedSaturation | Param::CalGreenSaturation | Param::CalBlueSaturation => {
            "Change the strength of this camera primary."
        }
    };
    let binding = if param == Param::SharpenMasking {
        format!(
            "{SLIDER} · Hold {} while dragging to preview the mask",
            if cfg!(target_os = "macos") { "Option" } else { "Alt" }
        )
    } else {
        SLIDER.into()
    };
    tip(
        param.key(),
        name,
        description,
        binding,
        div()
            .debug_selector(move || format!("develop-slider-{}", param.key()))
            .child(child),
    )
}

macro_rules! topics {
    ($($id:literal),+ $(,)?) => {
        const PAGES: &[(&str, &str)] = &[$(($id, include_str!(concat!("../docs/help/", $id, ".md")))),+];
    };
}
topics!(
    "import",
    "library",
    "people",
    "find-similar",
    "develop",
    "export",
    "album",
    "catalogs",
    "settings",
    "grid",
    "gallery",
    "timeline",
    "stacks",
    "keyword-list",
    "metadata",
    "loupe",
    "video",
    "compare",
    "survey",
    "navigator",
    "presets",
    "snapshots",
    "history",
    "quick",
    "histogram",
    "basic",
    "profile-browser",
    "tone-curve",
    "color-mixer",
    "color-grading",
    "detail",
    "lens",
    "transform",
    "effects",
    "calibration",
    "crop",
    "retouch",
    "masking",
    "soft-proofing",
);

fn heading(page: &str) -> (&str, &str) {
    let (title, body) = page.split_once('\n').unwrap_or((page, ""));
    (title.trim_start_matches("# "), body.trim())
}

fn settings_section(topic: &str) -> Option<(&'static str, &'static str)> {
    let section = crate::settings::Section::VISIBLE.into_iter().find(|part| part.id() == topic)?;
    let page = include_str!("../docs/help/settings.md");
    page.split("\n## ").skip(1).find_map(|block| {
        let (title, body) = block.split_once('\n')?;
        (title == section.label()).then_some((section.label(), body.trim()))
    })
}

fn help_block(paragraph: &'static str, app: WeakEntity<Laika>) -> AnyElement {
    if let Some(title) = paragraph.strip_prefix("## ").or_else(|| paragraph.strip_prefix("### ")) {
        return div().font_weight(FontWeight::SEMIBOLD).child(title).into_any_element();
    }
    if let Some((label, url)) = paragraph.strip_prefix('[')
        .and_then(|line| line.strip_suffix(')'))
        .and_then(|line| line.split_once("]("))
        .filter(|(_, url)| url.starts_with("https://") && !url.contains(char::is_whitespace))
    {
        return div().flex().items_start().child(
            Button::new(label).id(ui::id(url)).size(Size::Small).variant(Variant::Outline)
                .on_click(move |_, _, cx| {
                    let _ = app.update(cx, |app, cx| app.open_external_link(url, cx));
                }),
        ).into_any_element();
    }
    div().child(paragraph).into_any_element()
}

pub struct HelpDialog {
    pub dialog: Entity<Dialog>,
    _closed: Subscription,
}

pub fn on<E: StatefulInteractiveElement>(control: E, name: &str, description: &str, binding: impl AsRef<str>) -> E {
    if SUPPORTED {
        Tooltip::attach(control, text(name, description, binding))
    } else {
        control
    }
}

pub fn panel_help(id: &'static str, name: &str, cx: &mut Context<Laika>) -> Tooltip {
    tip(
        &format!("panel-help-{id}"),
        &format!("{name} help"),
        "Open the guide for this panel.",
        ACTIVATE,
        div().debug_selector(move || format!("panel-help-{id}")).child(
            Button::new("?")
                .id(ui::id(&format!("panel-help-button-{id}")))
                .aria_label(format!("{name} help"))
                .variant(Variant::Ghost)
                .size(Size::Small)
                .on_click(cx.listener(move |app, _, _, cx| app.open_help(Some(id), cx))),
        ),
    )
}

impl Laika {
    pub fn open_help(&mut self, topic: Option<&str>, cx: &mut Context<Self>) {
        let selected = topic
            .and_then(|id| {
                if let Some(section) = id.strip_prefix("settings/") {
                    return settings_section(section);
                }
                PAGES.iter().find(|(key, _)| *key == id).map(|(_, page)| heading(page))
            });
        let topic = topic.map(str::to_owned);
        let (title, body) = selected.unwrap_or(("Laika Help", ""));
        let p = ui::palette(cx);
        let t = ui::theme(cx);
        let app = cx.weak_entity();
        let close_focus = self.focus.clone();
        let dialog = cx.new(|cx: &mut Context<Dialog>| {
            let dialog = cx.weak_entity();
            Dialog::with_content(title, move || {
                let items = || {
                    PAGES.iter().map(|&(id, page)| {
                        let app = app.clone();
                        Button::new(heading(page).0)
                            .id(ui::id(id))
                            .variant(Variant::Ghost)
                            .on_click(move |_, window, cx| {
                                app.update(cx, |app, cx| {
                                    window.focus(&app.focus, cx);
                                    app.open_help(Some(id), cx);
                                })
                                .ok();
                            })
                            .into_any_element()
                    })
                };
                div()
                    .id("laika-help")
                    .debug_selector(|| "laika-help".into())
                    .w(px(508.0))
                    .max_w(px(508.0))
                    .flex()
                    .flex_col()
                    .gap(px(t.spacing.large))
                    .child(
                        div()
                            .id("help-content")
                            .debug_selector({
                                let topic = topic.clone();
                                move || topic.as_ref().map_or("help-content".into(), |topic| format!("help-topic-{topic}"))
                            })
                            .max_h(px(375.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(t.spacing.medium))
                            .text_color(p.text)
                            .when(selected.is_some(), |e| {
                                e.children(body.split("\n\n").filter(|paragraph| !paragraph.starts_with("<!--"))
                                    .map(|paragraph| help_block(paragraph, app.clone())))
                            })
                            .when(selected.is_none(), |e| e.children(items())),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(t.spacing.small))
                            .when(selected.is_some(), |e| {
                                e.child(
                                    Button::new("All topics")
                                        .id(ui::id("help-topics"))
                                        .variant(Variant::Ghost)
                                        .on_click({
                                            let app = app.clone();
                                            move |_, window, cx| {
                                                app.update(cx, |app, cx| {
                                                    window.focus(&app.focus, cx);
                                                    app.open_help(None, cx);
                                                })
                                                .ok();
                                            }
                                        }),
                                )
                            })
                            .child(
                                Button::new("Close")
                                    .id(ui::id("help-close"))
                                    .variant(Variant::Secondary)
                                    .on_click({
                                        let dialog = dialog.clone();
                                        let app = app.clone();
                                        move |_, window, cx| {
                                            dialog.update(cx, |dialog, cx| dialog.set_open(false, cx)).ok();
                                            app.update(cx, |app, cx| {
                                                app.help_dialog = None;
                                                window.focus(&app.focus, cx);
                                                cx.notify();
                                            })
                                            .ok();
                                        }
                                    }),
                            ),
                    )
            })
            .return_focus_to(&close_focus)
        });
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.help_dialog = None;
                cx.notify();
            }
        });
        self.help_dialog = Some(HelpDialog { dialog, _closed: closed });
        cx.notify();
    }

    pub fn schedule_develop_hint(&mut self, cx: &mut Context<Self>) {
        if !SUPPORTED
            || !self.prefs_enabled
            || self.module != Module::Develop
            || !self.has_photos()
            || self.develop_hint.is_some()
            || self.hint_pending
            || self.help_dialog.is_some()
        {
            return;
        }
        let next = Hint::ALL.into_iter().find(|hint| {
            (*hint != Hint::Reset || self.slider_used)
                && (self.prefs.value(&DEVELOP_HINTS) | self.seen_develop_hints) & hint.bit() == 0
        });
        if let Some(hint) = next {
            self.hint_pending = true;
            let app = cx.weak_entity();
            cx.defer(move |cx| {
                app.update(cx, |app, cx| {
                    app.hint_pending = false;
                    if app.module == Module::Develop && app.has_photos() && app.prefs.value(&DEVELOP_HINTS) & hint.bit() == 0 {
                        app.develop_hint = Some(hint);
                        app.seen_develop_hints |= hint.bit();
                        cx.notify();
                    }
                })
                .ok();
            });
        }
    }

    pub fn render_develop_hint(&self, cx: &mut Context<Self>) -> Option<Div> {
        let hint = self.develop_hint?;
        let message = match hint {
            Hint::Compare => {
                let key = Command::ToggleBefore.label(cx);
                if key.is_empty() { "Choose Before and After in the Develop menu.".into() }
                else { format!("Press {key} to open Before and After.") }
            }
            Hint::Catalog => "Export when you want a separate copy with the edits applied.".into(),
            Hint::Reset => "Double-click a slider or its label to reset it.".into(),
        };
        let t = ui::theme(cx);
        let p = ui::palette(cx);
        Some(
            div()
                .debug_selector(|| "develop-hint".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(t.spacing.medium))
                .justify_between()
                .px(px(t.spacing.medium))
                .py(px(t.spacing.xsmall))
                .bg(p.surface)
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(hint.title()))
                        .child(
                            div()
                                .text_size(px(t.typography.caption))
                                .text_color(p.text_muted)
                                .child(message),
                        ),
                )
                .child(
                    Button::new("Don’t show again")
                        .id(ui::id("hide-develop-hint"))
                        .size(Size::Small)
                        .variant(Variant::Outline)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if app.change_preferences(cx, |prefs| {
                                prefs.set(&DEVELOP_HINTS, prefs.value(&DEVELOP_HINTS) | hint.bit());
                            }) {
                                app.develop_hint = None;
                                window.focus(&app.focus, cx);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new("Got it")
                        .id(ui::id("dismiss-develop-hint"))
                        .variant(Variant::Secondary)
                        .size(Size::Small)
                    .on_click(cx.listener(|app, _, window, cx| {
                            app.develop_hint = None;
                        window.focus(&app.focus, cx);
                            cx.notify();
                        })),
                ),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Compare,
    Catalog,
    Reset,
}

impl Hint {
    pub(crate) const ALL: [Self; 3] = [Self::Compare, Self::Catalog, Self::Reset];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Compare => "Compare your edit",
            Self::Catalog => "Your edits go in the catalog",
            Self::Reset => "Reset one adjustment",
        }
    }

    pub(crate) fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Side;

    #[test]
    fn contextual_panels_have_help_pages() {
        let index = include_str!("../docs/user-guide.md");
        for id in Side::DevelopLeft
            .sections()
            .iter()
            .chain(Side::DevelopRight.sections())
            .map(|section| section.id())
            .chain(["crop", "retouch", "masking", "profile-browser", "soft-proofing", "album"])
        {
            assert!(
                PAGES.iter().any(|(key, page)| *key == id && !heading(page).1.is_empty()),
                "{id}"
            );
            assert!(index.contains(&format!("help/{id}.md")), "{id}");
        }
        assert_eq!(Hint::Compare.bit() | Hint::Catalog.bit() | Hint::Reset.bit(), 7);
    }
}
