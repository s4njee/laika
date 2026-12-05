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

/// System monospace face for numeric readouts (the design's Geist Mono fallback). In a
/// browser, where there are no system faces, one the page carries.
pub const MONO: &str = if cfg!(target_family = "wasm") { "IBM Plex Mono" } else { "Menlo" };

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
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(layout::SECTION_TITLE))
        .text_size(px(t.typography.body))
        .font_weight(FontWeight::MEDIUM)
        .child(title.into())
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
