//! Shared styling helpers. Colours come from the mkit theme; the few roles the theme does not name
//! (muted fills, input outlines) are derived from it the way the mkit design language defines them.

use gpui_pre::{
    App, Div, FontWeight, Hsla, IntoElement, ParentElement, Rgba, SharedString, Styled, Svg, div,
    prelude::*, px, svg,
};
use mkit::core::theme::{
    ControlTokens, SHADCN_DARK, SpacingTokens, Theme, TypographyTokens,
};

use crate::assets::Icon;

/// mkit's shadcn dark theme, tightened for a dense pro-app layout: one step smaller type,
/// shorter controls and a smaller spacing scale. Every mkit component reads these tokens.
pub const COMPACT_DARK: Theme = Theme {
    typography: TypographyTokens {
        caption: 11.0,
        body: 13.0,
        body_emphasis: 13.0,
        heading_small: 14.0,
        heading: 17.0,
        heading_large: 24.0,
    },
    spacing: SpacingTokens {
        none: 0.0,
        xsmall: 3.0,
        small: 6.0,
        medium: 8.0,
        large: 12.0,
        xlarge: 16.0,
        xxlarge: 24.0,
    },
    controls: ControlTokens { xsmall: 24.0, small: 26.0, medium: 28.0, large: 32.0 },
    ..SHADCN_DARK
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn appearance_theme(
    interface: crate::appearance::Interface,
    system: crate::appearance::SystemAccess,
    window: gpui_pre::WindowAppearance,
) -> Theme {
    use crate::settings::Appearance;
    use gpui_pre::WindowAppearance;
    use mkit::core::{contrast::contrast_ratio, theme::{HIGH_CONTRAST, SHADCN_LIGHT}};

    let preference = match (interface.theme, window) {
        (Appearance::System, WindowAppearance::Light | WindowAppearance::VibrantLight) => Appearance::Light,
        (Appearance::System, _) => Appearance::Dark,
        (preference, _) => preference,
    };
    let light = preference == Appearance::Light;
    let mut theme = if interface.density == crate::appearance::Density::Regular { SHADCN_DARK } else { COMPACT_DARK };
    match preference {
        Appearance::Light => {
            theme.name = "laika-light";
            theme.colors = SHADCN_LIGHT.colors;
            theme.colors.background = gray(0xe7);
            theme.colors.surface = gray(0xf3);
            theme.colors.text_muted = gray(0x5d);
            theme.colors.border = gray(0xcb);
            theme.shadows = SHADCN_LIGHT.shadows;
        }
        Appearance::Editing => {
            theme.name = "laika-editing";
            theme.colors.background = gray(0x08);
            theme.colors.surface = gray(0x11);
            theme.colors.elevated_surface = gray(0x1b);
            theme.colors.border = gray(0x34);
        }
        Appearance::Dark | Appearance::System => {}
    }
    if interface.contrast.resolve(system.increase_contrast) {
        theme.name = HIGH_CONTRAST.name;
        theme.borders = HIGH_CONTRAST.borders;
        theme.shadows = HIGH_CONTRAST.shadows;
        if light {
            theme.colors.background = gpui_pre::rgb(0xffffff);
            theme.colors.surface = gpui_pre::rgb(0xffffff);
            theme.colors.elevated_surface = gray(0xe8);
            theme.colors.text = gpui_pre::rgb(0x000000);
            theme.colors.text_muted = gray(0x33);
            theme.colors.disabled = gray(0x55);
            theme.colors.border = gray(0x33);
            theme.colors.focus = gpui_pre::rgb(0x003e96);
        } else {
            theme.colors = HIGH_CONTRAST.colors;
        }
    }
    if let Some(accent) = interface.accent.color(light) {
        let black = gpui_pre::rgb(0x000000);
        let white = gpui_pre::rgb(0xffffff);
        theme.colors.accent = accent;
        theme.colors.accent_text = if contrast_ratio(accent, black) > contrast_ratio(accent, white) { black } else { white };
        if contrast_ratio(accent, theme.colors.surface) >= 3.0 {
            theme.colors.focus = accent;
        }
    }
    let factor = scale_factor(interface.scale);
    let text_factor = factor * scale_factor(interface.text_scale);
    let typography = &mut theme.typography;
    typography.caption *= text_factor;
    typography.body *= text_factor;
    typography.body_emphasis *= text_factor;
    typography.heading_small *= text_factor;
    typography.heading *= text_factor;
    typography.heading_large *= text_factor;
    let spacing = &mut theme.spacing;
    spacing.xsmall *= factor;
    spacing.small *= factor;
    spacing.medium *= factor;
    spacing.large *= factor;
    spacing.xlarge *= factor;
    spacing.xxlarge *= factor;
    let controls = &mut theme.controls;
    controls.xsmall *= factor;
    controls.small *= factor;
    controls.medium *= factor;
    controls.large *= factor;
    theme.radii.small *= factor;
    theme.radii.medium *= factor;
    theme.radii.large *= factor;
    for shadow in [&mut theme.shadows.small, &mut theme.shadows.medium, &mut theme.shadows.large] {
        shadow.x *= factor;
        shadow.y *= factor;
        shadow.blur *= factor;
        shadow.spread *= factor;
    }
    theme
}

pub(crate) fn scale_factor(percent: f64) -> f32 {
    percent.clamp(90.0, 150.0) as f32 / 100.0
}

struct InterfaceScale(f32);
impl gpui_pre::Global for InterfaceScale {}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn set_interface_scale(scale: f64, cx: &mut App) {
    let factor = scale_factor(scale);
    if cx.try_global::<InterfaceScale>().is_none_or(|scale| scale.0 != factor) {
        cx.set_global(InterfaceScale(factor));
        cx.refresh_windows();
    }
}

/// Resize custom chrome with UI scale, independently of the type scale.
pub(crate) fn scaled(size: f32, cx: &App) -> gpui_pre::Pixels {
    px(size * cx.try_global::<InterfaceScale>().map_or(1.0, |scale| scale.0))
}

/// Fixed layout sizes that are not theme tokens.
pub mod layout {
    pub const HEADER: f32 = 44.0;
    pub const TOOLBAR: f32 = 38.0;
    pub const LEFT_PANEL: f32 = 236.0;
    pub const RIGHT_PANEL: f32 = 276.0;
    /// The label column of form rows.
    pub const LABEL: f32 = 72.0;
    pub const SECTION_TITLE: f32 = 20.0;
    pub const PANEL_HEADER: f32 = 32.0;
    pub const ICON: f32 = 14.0;
    pub const ICON_SMALL: f32 = 12.0;
    pub const VALUE_WIDTH: f32 = 46.0;
    pub const FILMSTRIP: f32 = 96.0;
    pub const FILMSTRIP_BAR: f32 = 24.0;
    pub const FILMSTRIP_CELL: (f32, f32) = (94.0, 64.0);
    pub const FILMSTRIP_THUMB: (f32, f32) = (84.0, 56.0);
}

#[cfg(any(target_os = "macos", target_os = "linux", target_family = "wasm"))]
pub const SANS: &str = "IBM Plex Sans";
#[cfg(not(any(target_os = "macos", target_os = "linux", target_family = "wasm")))]
pub const SANS: &str = "Segoe UI";
#[cfg(any(target_os = "macos", target_os = "linux", target_family = "wasm"))]
pub const MONO: &str = "IBM Plex Mono";
#[cfg(not(any(target_os = "macos", target_os = "linux", target_family = "wasm")))]
pub const MONO: &str = "Menlo";

const fn gray(level: u8) -> Rgba {
    let value = level as f32 / 255.0;
    Rgba { r: value, g: value, b: value, a: 1.0 }
}

pub(crate) const PHOTO_SURROUND: Rgba = gray(0x30);
pub(crate) const PHOTO_TEXT: Rgba = gray(0xfa);
pub(crate) const PHOTO_TEXT_MUTED: Rgba = gray(0xca);

pub(crate) fn surround_ink(surround: Rgba) -> Rgba {
    use mkit::core::contrast::contrast_ratio;
    let dark = gpui_pre::rgb(0x161616);
    if contrast_ratio(dark, surround) >= 4.5 { dark } else { PHOTO_TEXT }
}

pub(crate) fn label_tint(index: usize, background: Rgba) -> Rgba {
    let color = crate::catalog::LABEL_COLORS[index.min(4)].1;
    mkit::core::contrast::composite(rgba(color, 0.23).into(), background)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Rgba,
    pub surface: Rgba,
    pub elevated: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub border: Rgba,
    pub accent_text: Rgba,
    pub disabled: Rgba,
    /// Hover and selected-row fill: text mixed into the background at 12%.
    pub muted: Rgba,
}

pub fn palette(cx: &App) -> Palette {
    let t = cx.global::<Theme>();
    let c = t.colors;
    Palette {
        background: c.background,
        surface: c.surface,
        elevated: c.elevated_surface,
        text: c.text,
        text_muted: c.text_muted,
        border: c.border,
        accent_text: c.accent_text,
        disabled: c.disabled,
        muted: mix(c.background, c.text, 0.12),
    }
}

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

pub fn rgba(hex: u32, alpha: f32) -> Hsla {
    let mut c = gpui_pre::rgb(hex);
    c.a = alpha;
    c.into()
}

pub fn icon(icon: Icon, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(icon.path()).size(px(size)).flex_none().text_color(color.into())
}

/// A stable element id for mkit's builder components, which otherwise number themselves per render.
pub fn id(key: &str) -> usize {
    key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
        as usize
}

/// A panel section title row, e.g. "Navigator", "History".
pub fn section_title(title: impl Into<SharedString>, cx: &App) -> Div {
    let title = title.into();
    let title = crate::strings::text(cx, title.as_ref()).to_owned();
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(scaled(layout::SECTION_TITLE, cx))
        .text_size(px(t.typography.body))
        .font_weight(FontWeight::MEDIUM)
        .child(title)
}

/// The small muted group label inside a panel, e.g. "Tone", "Presence".
pub fn group_label(label: impl Into<SharedString>, cx: &App) -> Div {
    let p = palette(cx);
    let t = theme(cx);
    div()
        .text_size(px(t.typography.caption))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_muted)
        .child(label.into())
}

/// A muted monospaced numeric readout.
pub fn numeric(text: impl Into<SharedString>, cx: &App) -> Div {
    let p = palette(cx);
    let t = theme(cx);
    div().font_family(MONO).text_size(px(t.typography.caption)).text_color(p.text_muted).child(text.into())
}

pub fn vertical_rule(cx: &App) -> impl IntoElement {
    div().w(px(1.0)).h(px(20.0)).flex_none().bg(palette(cx).border)
}

/// A muted-fill row that highlights on hover; used for the catalog lists and presets.
pub fn list_row(key: impl Into<SharedString>, selected: bool, cx: &App) -> gpui_pre::Stateful<Div> {
    let p = palette(cx);
    let t = theme(cx);
    div()
        .id(gpui_pre::ElementId::Name(key.into()))
        .h(px(t.controls.small))
        .px(px(t.spacing.small))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(t.spacing.small))
        .rounded(px(t.radii.small))
        .text_size(px(t.typography.body))
        .text_color(p.text)
        .cursor_pointer()
        .when(selected, |e| e.bg(p.muted))
        .hover(move |s| s.bg(p.muted))
}

/// A colour-label dot (red, yellow, green, blue or purple, by `index`).
pub fn label_dot(index: usize, size: f32) -> Div {
    let color = crate::catalog::LABEL_COLORS[index.min(4)].1;
    div().flex_none().size(px(size)).rounded(px(size / 2.0)).bg(rgba(color, 1.0))
}

/// Rejected photos are shown dimmed.
pub const REJECTED_OPACITY: f32 = 0.3;
pub(crate) fn shortcut_hint(description: &str, command: crate::shortcuts::Command, cx: &gpui_pre::App) -> String {
    format!("{description}  {}", command.label(cx))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::{appearance::{AccessMode, Accent, Density, Interface, SystemAccess}, settings::{Appearance, Prefs}};
    use gpui_pre::WindowAppearance;

    fn theme_for(theme: Appearance, scale: f64, window: WindowAppearance) -> Theme {
        let interface = Interface { theme, scale, ..Prefs::default().interface() };
        appearance_theme(interface, SystemAccess::default(), window)
    }

    #[test]
    fn system_tracks_the_platform_and_explicit_themes_override_it() {
        let light = theme_for(Appearance::Light, 100.0, WindowAppearance::Dark);
        let dark = theme_for(Appearance::Dark, 100.0, WindowAppearance::Light);
        let editing = theme_for(Appearance::Editing, 100.0, WindowAppearance::Light);
        assert_eq!(theme_for(Appearance::System, 100.0, WindowAppearance::VibrantLight), light);
        assert_eq!(theme_for(Appearance::System, 100.0, WindowAppearance::VibrantDark), dark);
        assert_eq!(dark, COMPACT_DARK);
        assert!(editing.colors.background.r < dark.colors.background.r);
        assert!(editing.colors.surface.r < dark.colors.surface.r);
        assert!(light.colors.background.r > dark.colors.background.r);
        for color in [light.colors.background, light.colors.surface, editing.colors.surface, PHOTO_SURROUND] {
            assert_eq!(color.r, color.g);
            assert_eq!(color.g, color.b);
        }
    }

    #[test]
    fn scale_uses_base_tokens_and_keeps_the_theme_palette() {
        let dark = |scale| theme_for(Appearance::Dark, scale, WindowAppearance::Light);
        assert_eq!(dark(89.0), dark(90.0));
        assert_eq!(dark(151.0), dark(150.0));
        let large = dark(150.0);
        assert_eq!(large.colors, COMPACT_DARK.colors);
        assert_eq!(large.typography.body, 19.5);
        assert_eq!(large.spacing.medium, 12.0);
        assert_eq!(large.controls.small, 39.0);
        assert_eq!(large.radii.small, 6.0);
        assert_eq!(dark(100.0), COMPACT_DARK);
    }

    #[test]
    fn appearance_density_text_scale_and_accessibility_compose_with_accent() {
        let compact = Prefs::default().interface();
        let regular = Interface { density: Density::Regular, ..compact };
        let system = SystemAccess { reduce_motion: true, increase_contrast: true };
        let colored = Interface {
            theme: Appearance::Light, scale: 112.75, text_scale: 125.0,
            density: Density::Regular, accent: Accent::Blue, ..regular
        };

        let neutral = appearance_theme(regular, SystemAccess::default(), WindowAppearance::Dark);
        assert!(neutral.controls.small > COMPACT_DARK.controls.small);
        let base = appearance_theme(Interface { text_scale: 100.0, ..colored }, system, WindowAppearance::Dark);
        let enlarged = appearance_theme(colored, system, WindowAppearance::Dark);
        assert_eq!(base.spacing, enlarged.spacing);
        assert_eq!(base.controls, enlarged.controls);
        assert!(enlarged.typography.body > base.typography.body);
        assert_eq!(enlarged.name, mkit::core::theme::HIGH_CONTRAST.name);
        assert_eq!(enlarged.colors.accent, Accent::Blue.color(true).unwrap());
        assert!(mkit::core::contrast::contrast_ratio(enlarged.colors.accent, enlarged.colors.accent_text) >= 4.5);
        assert!(compact.motion.resolve(system.reduce_motion));
        assert!(!AccessMode::Off.resolve(system.reduce_motion));
        assert!(AccessMode::On.resolve(false));
    }
}
