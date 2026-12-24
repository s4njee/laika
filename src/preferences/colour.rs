//! Connected monitor profiles and defaults for proofing and output.

use gpui_pre::{Context, Div, FontWeight, Window, div, prelude::*, px};
use mkit::select::OptionItem;

use super::{Panel, Picker, Snapshot};
use crate::{
    develop_defaults::OverlayColor,
    imaging::{output::ColorSpace, proof::Intent},
    settings::*,
    ui::{palette, theme},
};

impl Panel {
    pub(super) fn colour_default_control(
        &mut self,
        def: &'static Definition,
        prefs: &Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let id = def.id;
        if id == PROOF_DEFAULT_PROFILE.definition.id {
            let path = prefs.get(&PROOF_DEFAULT_PROFILE).as_deref();
            return Some(self.path_row(path, Picker::ProofProfile, path.is_some(), cx));
        }
        let option = |value: &str, label: &str| OptionItem::new(format!("value:{value}"), label);
        let (options, selection) = match id {
            id if id == PROOF_DEFAULT_INTENT.definition.id => (
                [Intent::Perceptual, Intent::Relative]
                    .into_iter()
                    .map(|intent| option(intent.id(), intent.label()))
                    .collect(),
                format!("value:{}", prefs.value(&PROOF_DEFAULT_INTENT).id()),
            ),
            id if id == GAMUT_WARNING_COLOR.definition.id => (
                OverlayColor::OPTIONS
                    .iter()
                    .map(|(id, label)| option(id, label))
                    .collect(),
                format!("value:{}", prefs.value(&GAMUT_WARNING_COLOR).id()),
            ),
            id if id == EXPORT_COLOR_SPACE.definition.id
                || id == EDITOR_COLOR_SPACE.definition.id =>
            {
                let (default, current) = if id == EXPORT_COLOR_SPACE.definition.id {
                    (
                        "Use Export Preset or Last Export",
                        prefs.value(&EXPORT_COLOR_SPACE),
                    )
                } else {
                    (
                        "Use Last Edit In Settings",
                        prefs.value(&EDITOR_COLOR_SPACE),
                    )
                };
                let choices = std::iter::once(OptionItem::new("last", default))
                    .chain(
                        ColorSpace::ALL
                            .into_iter()
                            .map(|space| option(space.id(), space.label())),
                    )
                    .collect();
                (
                    choices,
                    current.map_or_else(|| "last".into(), |space| format!("value:{}", space.id())),
                )
            }
            _ => return None,
        };
        Some(self.setting_picker(def, options, selection, "settings-colour", window, cx))
    }

    pub(super) fn monitor_controls(&self, state: &Snapshot, cx: &Context<Self>) -> Div {
        if state.monitors.is_empty() {
            return self.note("Display details are unavailable for this window.", cx);
        }
        let choices = state.prefs.get(&DISPLAY_OVERRIDES);
        let t = theme(cx);
        let p = palette(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(state.monitors.iter().map(|entry| {
                let monitor = &entry.monitor;
                let id = &monitor.key;
                let choice = choices.get(id);
                let profile = choice.and_then(|choice| choice.profile.as_ref());
                let hdr = choice.is_some_and(|choice| choice.hdr_preview);
                let profile_disabled = state.safe_mode || !entry.allows_profile;
                let default_key = id.clone();
                let system_key = id.clone();
                let srgb_key = id.clone();
                let file_key = id.clone();
                let hdr_key = id.clone();
                let hdr_label = if hdr {
                    "Turn HDR Preview Off"
                } else {
                    "Turn HDR Preview On"
                };
                let active_label = if entry.current {
                    " · Current window"
                } else {
                    ""
                };
                let path = match profile {
                    Some(DisplayPreference::Profile(path)) => Some(path),
                    _ => None,
                };
                let capacity = match monitor.hdr {
                    Some(true) if hdr => "HDR preview preference on",
                    Some(true) => "HDR-capable · Preview preference off",
                    Some(false) => "Standard dynamic range",
                    None => "HDR capability unavailable",
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .p(px(t.spacing.small))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(t.radii.medium))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}{active_label}", monitor.name)),
                    )
                    .child(self.note(format!("{} · {}", entry.profile, entry.source), cx))
                    .children(entry.detail.map(|detail| self.note(detail, cx)))
                    .children(path.map(|path| self.note(path.display().to_string(), cx)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(self.button(
                                format!("settings-monitor-default-{id}"),
                                "Use Default",
                                profile_disabled || profile.is_none(),
                                move |panel, _, cx| {
                                    let _ = panel.owner.update(cx, |app, cx| {
                                        app.set_monitor_profile(&default_key, None, cx)
                                    });
                                },
                                cx,
                            ))
                            .child(self.button(
                                format!("settings-monitor-system-{id}"),
                                "Use System",
                                profile_disabled
                                    || matches!(profile, Some(DisplayPreference::System)),
                                move |panel, _, cx| {
                                    let _ = panel.owner.update(cx, |app, cx| {
                                        app.set_monitor_profile(
                                            &system_key,
                                            Some(DisplayPreference::System),
                                            cx,
                                        )
                                    });
                                },
                                cx,
                            ))
                            .child(self.button(
                                format!("settings-monitor-srgb-{id}"),
                                "Use sRGB",
                                profile_disabled
                                    || matches!(profile, Some(DisplayPreference::Srgb)),
                                move |panel, _, cx| {
                                    let _ = panel.owner.update(cx, |app, cx| {
                                        app.set_monitor_profile(
                                            &srgb_key,
                                            Some(DisplayPreference::Srgb),
                                            cx,
                                        )
                                    });
                                },
                                cx,
                            ))
                            .child(self.button(
                                format!("settings-monitor-profile-{id}"),
                                "Choose ICC Profile…",
                                profile_disabled || state.choosing_profile,
                                move |panel, _, cx| {
                                    let _ = panel.owner.update(cx, |app, cx| {
                                        app.choose_monitor_profile(file_key.clone(), cx)
                                    });
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.note(capacity, cx))
                            .when(monitor.hdr == Some(true), |row| {
                                row.child(self.button(
                                    format!("settings-monitor-hdr-{id}"),
                                    hdr_label,
                                    state.safe_mode,
                                    move |panel, _, cx| {
                                        let _ = panel.owner.update(cx, |app, cx| {
                                            app.set_monitor_hdr_preview(&hdr_key, !hdr, cx)
                                        });
                                    },
                                    cx,
                                ))
                            }),
                    )
            }))
    }
}
