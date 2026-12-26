use gpui_pre::{AnyElement, Context, IntoElement, PathPromptOptions};
use mkit::button::{Button, Size, Variant};

use super::{Note, Resolved};
use crate::{
    app::Laika,
    imaging::space,
    settings::{DISPLAY, DISPLAY_OVERRIDES, DisplayPreference},
    ui,
};

impl Laika {
    pub(crate) fn display_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = space::display();
        let current = self.monitor_status().iter().find(|entry| entry.current);
        let label = if let Some(entry) = current {
            format!(
                "{} · {} ({})",
                entry.monitor.name, entry.profile, entry.source
            )
        } else {
            match self.display.note {
                Note::SystemFallback | Note::ProfileUnavailable => {
                    "Display · sRGB (fallback)".into()
                }
                #[cfg(target_os = "macos")]
                Note::SurfaceFallback => "Display · sRGB (fallback)".into(),
                #[cfg(target_os = "linux")]
                Note::Compositor => "Display · sRGB (Wayland)".into(),
                _ => format!("Display · {}", name.name()),
            }
        };
        Button::new(label)
            .id(ui::id("display-status"))
            .variant(Variant::Ghost)
            .size(Size::Small)
            .on_click(
                cx.listener(|this, _, _, cx| this.open_settings_at(DISPLAY.definition.id, cx)),
            )
            .into_any_element()
    }

    pub(crate) fn set_display_preference(
        &mut self,
        preference: DisplayPreference,
        cx: &mut Context<Self>,
    ) {
        if self.safe_mode {
            self.show_notice("The display stays on sRGB in Safe Mode.", cx);
            return;
        }
        if self.prefs.get(&DISPLAY) == &preference {
            return;
        }
        if self.change_preferences(cx, |prefs| prefs.set(&DISPLAY, preference)) {
            self.recheck_display(cx);
        }
    }

    pub(crate) fn recheck_display(&mut self, cx: &mut Context<Self>) {
        self.display.checked = None;
        cx.notify();
    }

    pub(crate) fn choose_display_profile(&mut self, cx: &mut Context<Self>) {
        self.pick_display_profile(None, cx);
    }

    pub(crate) fn choose_monitor_profile(&mut self, key: String, cx: &mut Context<Self>) {
        self.pick_display_profile(Some(key), cx);
    }

    pub(crate) fn set_monitor_profile(
        &mut self,
        key: &str,
        profile: Option<DisplayPreference>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_choose_monitor_profile(Some(key)) {
            return;
        }
        if self.change_preferences(cx, |prefs| {
            let monitors = prefs.edit(&DISPLAY_OVERRIDES);
            let choice = monitors.entry(key.to_owned()).or_default();
            choice.profile = profile;
            if choice.profile.is_none() && !choice.hdr_preview {
                monitors.remove(key);
            }
        }) {
            self.recheck_display(cx);
        }
    }

    pub(crate) fn set_monitor_hdr_preview(
        &mut self,
        key: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.safe_mode
            || !self
                .monitor_status()
                .iter()
                .any(|entry| entry.monitor.key == key && entry.monitor.hdr == Some(true))
        {
            return;
        }
        self.change_preferences(cx, |prefs| {
            let monitors = prefs.edit(&DISPLAY_OVERRIDES);
            let choice = monitors.entry(key.to_owned()).or_default();
            choice.hdr_preview = enabled;
            if choice.profile.is_none() && !enabled {
                monitors.remove(key);
            }
        });
    }

    fn can_choose_monitor_profile(&self, key: Option<&str>) -> bool {
        !self.safe_mode
            && match key {
                Some(key) => self
                    .monitor_status()
                    .iter()
                    .any(|entry| entry.monitor.key == key && entry.allows_profile),
                None => self.display.note.allows_profile(),
            }
    }

    fn pick_display_profile(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.display.choosing || !self.can_choose_monitor_profile(key.as_deref()) {
            return;
        }
        self.display.choosing = true;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose ICC Profile".into()),
        });
        let worker = cx.background_executor().clone();
        cx.spawn(async move |app, cx| {
            let picked = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let checked = match picked {
                Some(path) => {
                    worker
                        .spawn(async move {
                            let valid = Resolved::file(&path).profile.is_some();
                            Some((path, valid))
                        })
                        .await
                }
                None => None,
            };
            let _ = app.update(cx, |app, cx| {
                app.display.choosing = false;
                match checked {
                    Some((path, true)) if app.can_choose_monitor_profile(key.as_deref()) => {
                        let profile = DisplayPreference::Profile(path);
                        match &key {
                            Some(key) => app.set_monitor_profile(key, Some(profile), cx),
                            None => app.set_display_preference(profile, cx),
                        }
                    }
                    Some((_, false)) => app.show_notice(
                        "Choose a readable RGB ICC profile with matrix and tone curves.",
                        cx,
                    ),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Laika {
    pub(crate) fn display_settings_status(&self) -> (bool, bool, String, Option<&'static str>) {
        (
            !self.safe_mode && self.display.note.allows_profile(),
            self.display.choosing,
            format!("Active profile · {}", space::display().name()),
            self.display.note.description(),
        )
    }
}
