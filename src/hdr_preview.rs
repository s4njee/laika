//! The Develop view's range controls. The SDR rendition uses the same shoulder as gain map export.

use gpui_pre::{Context, Div, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};

use crate::app::{Laika, Module};
use crate::imaging::Show;
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Standard,
    Hdr,
    SdrRendition,
}

impl Mode {
    pub(crate) fn is_hdr(self) -> bool {
        self == Self::Hdr
    }
}

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::Layer;

impl Laika {
    pub(crate) fn hdr_preview_mode(&self) -> Mode {
        if self.module == Module::Develop
            && self.show_mode() == Show::Photo
            && self.has_photos()
            && !crate::imaging::cutout::active(&self.photo().settings)
            && !self.proof.on
            && !matches!(self.target, Some(crate::target::TargetTool::Film(_)))
        {
            self.hdr_preview
        } else {
            Mode::Standard
        }
    }

    fn set_hdr_preview(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.hdr_preview != mode {
            self.hdr_preview = mode;
            self.request_develop(cx);
            cx.notify();
        }
    }

    pub(crate) fn render_hdr_preview(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.hdr_preview;
        let hdr = mode != Mode::Standard;
        let reported = self.loupe.range.get();
        let label = if !hdr {
            None
        } else if self.hdr_preview_mode() == Mode::Standard {
            Some("HDR paused")
        } else if reported == Mode::SdrRendition {
            Some("SDR rendition")
        } else if self.hdr_display_enabled(cx) {
            None
        } else {
            Some("SDR display preview")
        };
        let p = palette(cx);
        let t = theme(cx);
        let histogram = self.scope_view() == crate::view_aids::Scope::Histogram;
        div()
            .flex()
            .flex_col()
            .gap(px(t.spacing.xsmall))
            .when(reported.is_hdr() && histogram, |row| {
                row.child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(t.typography.caption))
                        .text_color(p.text_muted)
                        .child("Black")
                        .child("SDR white")
                        .child(format!("+{} EV", crate::imaging::hdr::STOPS)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(t.spacing.xsmall))
                    .child(
                        div().debug_selector(|| "hdr-preview-toggle".into()).child(
                            Button::new("HDR")
                                .id(ui::id("hdr-preview"))
                                .size(ButtonSize::Small)
                                .variant(if hdr {
                                    ButtonVariant::Secondary
                                } else {
                                    ButtonVariant::Ghost
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_hdr_preview(
                                        if hdr { Mode::Standard } else { Mode::Hdr },
                                        cx,
                                    );
                                })),
                        ),
                    )
                    .when(hdr, |row| {
                        row.child(
                            div().debug_selector(|| "hdr-sdr-rendition".into()).child(
                                Button::new("Preview SDR")
                                    .id(ui::id("hdr-sdr-rendition"))
                                    .size(ButtonSize::Small)
                                    .variant(if mode == Mode::SdrRendition {
                                        ButtonVariant::Secondary
                                    } else {
                                        ButtonVariant::Ghost
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_hdr_preview(
                                            if mode == Mode::SdrRendition {
                                                Mode::Hdr
                                            } else {
                                                Mode::SdrRendition
                                            },
                                            cx,
                                        );
                                    })),
                            ),
                        )
                    })
                    .children(label.map(|label| {
                        div()
                            .text_size(px(t.typography.caption))
                            .text_color(p.text_muted)
                            .child(label)
                    })),
            )
    }

    #[cfg(not(target_os = "macos"))]
    fn hdr_display_enabled(&self, _cx: &gpui_pre::App) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    pub(super) fn hdr_display_enabled(&self, _cx: &gpui_pre::App) -> bool {
        Layer::supported()
            && !self.safe_mode
            && self.monitor_status().iter().any(|entry| {
                entry.current
                    && entry.monitor.hdr == Some(true)
                    && self
                        .prefs
                        .get(&crate::settings::DISPLAY_OVERRIDES)
                        .get(&entry.monitor.key)
                        .is_some_and(|preference| preference.hdr_preview)
            })
    }
}
