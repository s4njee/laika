//! Startup and in-app setup guidance for the locally installed FFmpeg tools.

use std::path::{Path, PathBuf};

use gpui_pre::{App, Context, Div, Task, WeakEntity, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};

use crate::{app::Laika, settings::FFMPEG_BINARY, ui};

use super::{
    Tool,
    tools::{Binaries, Check},
};

#[cfg(target_os = "macos")]
pub(crate) const INSTALL_URL: &str = "https://ffmpeg.martin-riedl.de/";
#[cfg(target_os = "linux")]
pub(crate) const INSTALL_URL: &str = "https://ffmpeg.org/download.html#build-linux";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Status([Check; 3]);

impl Status {
    fn check(self, tool: Tool) -> Check {
        self.0[tool as usize]
    }
}

#[derive(Default)]
pub(crate) struct Availability {
    location: Option<PathBuf>,
    status: Option<Status>,
    task: Option<Task<()>>,
}

impl Availability {
    #[cfg(test)]
    pub(crate) fn simulate_missing(&mut self) {
        self.task = None;
        self.status = Some(Status([Check::Missing; 3]));
    }

    pub(crate) fn missing(&self, tool: Tool) -> bool {
        self.status
            .is_some_and(|status| status.check(tool) != Check::Ready)
    }

    fn message(&self, needs: &[Tool]) -> Option<String> {
        let status = self.status?;
        let &tool = needs
            .iter()
            .find(|&&tool| status.check(tool) != Check::Ready)?;
        let label = tool.label();
        if status.check(tool) == Check::Unusable {
            return Some(format!(
                "{label} can’t run, so check the FFmpeg location in Settings → Files."
            ));
        }
        if tool == Tool::Ffmpeg && self.location.is_some() {
            return Some("The selected FFmpeg is missing, so choose its new location or use System FFmpeg in Settings → Files.".into());
        }
        if cfg!(target_os = "linux") && Path::new("/.flatpak-info").is_file() {
            return Some(format!(
                "{label} is unavailable in this Flatpak, so choose tools accessible inside it or use the AppImage with system FFmpeg."
            ));
        }
        #[cfg(target_os = "macos")]
        let action = format!("run the {label} installer for your Mac");
        #[cfg(target_os = "linux")]
        let action = format!(
            "install your distribution’s ffmpeg package for {}",
            tool.label()
        );
        let next = if tool == Tool::Ffplay {
            " to hear clip audio"
        } else {
            " and choose Check Again"
        };
        Some(format!("{label} is missing, so {action}{next}."))
    }
}

impl Laika {
    pub(crate) fn check_video_tools(&mut self, again: bool, cx: &mut Context<Self>) {
        let location = self.prefs.get(&FFMPEG_BINARY).clone();
        let changed = self.video_availability.location != location;
        if !again
            && !changed
            && (self.video_availability.status.is_some() || self.video_availability.task.is_some())
        {
            return;
        }
        let old = self.video_availability.status;
        self.video_availability.location = location.clone();
        if changed {
            self.video_availability.status = None;
        }
        super::configure(&self.prefs);
        let job = cx.background_executor().spawn(async move {
            let binaries = Binaries::for_path(location);
            Status(Tool::ALL.map(|tool| binaries.check(tool)))
        });
        self.video_availability.task = Some(cx.spawn(async move |app, cx| {
            let status = job.await;
            let _ = app.update(cx, |app, cx| {
                app.video_availability.task = None;
                app.video_availability.status = Some(status);
                if status.check(Tool::Ffmpeg) == Check::Ready
                    && (changed
                        || again
                        || old.is_some_and(|old| old.check(Tool::Ffmpeg) != Check::Ready))
                {
                    let ids: Vec<_> = app
                        .thumbs
                        .keys()
                        .chain(app.thumb_failed.keys())
                        .copied()
                        .collect();
                    for id in ids {
                        if app.catalog.contains(id) && app.catalog.photo(id).exif.video.is_some() {
                            app.forget_thumb(id, cx);
                        }
                    }
                    app.clear_video_scrub(cx);
                    app.retry_video_frame(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Shared missing-tool notice for dialogs owned by the Library window.
pub(crate) fn notice(
    owner: WeakEntity<Laika>,
    needs: &[Tool],
    in_settings: bool,
    cx: &App,
) -> Option<Div> {
    let app = owner.upgrade()?;
    app.read(cx)
        .video_availability
        .notice(owner, needs, in_settings)
}

impl Availability {
    pub(crate) fn notice(
        &self,
        owner: WeakEntity<Laika>,
        needs: &[Tool],
        in_settings: bool,
    ) -> Option<Div> {
        let missing = self.message(needs);
        if !in_settings && missing.is_none() {
            return None;
        }
        let checking = self.task.is_some();
        let text = if in_settings && checking {
            "Checking FFmpeg, FFprobe and FFplay…".into()
        } else {
            missing
                .clone()
                .unwrap_or_else(|| "FFmpeg, FFprobe and FFplay are ready.".into())
        };
        let button = |label: &'static str, id| {
            Button::new(label)
                .id(ui::id(id))
                .size(Size::Small)
                .variant(Variant::Secondary)
        };
        let retry = owner.clone();
        let setup = owner.clone();
        Some(
            div()
                .debug_selector(|| "ffmpeg-status".into())
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(text)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .when(missing.is_some(), |actions| {
                            actions.child(div().debug_selector(|| "ffmpeg-get".into()).child(
                                button("Get FFmpeg…", "get-ffmpeg").on_click(move |_, _, cx| {
                                    let _ = owner.update(cx, |app, cx| {
                                        app.open_external_link(INSTALL_URL, cx)
                                    });
                                }),
                            ))
                        })
                        .when(!in_settings, |actions| {
                            actions.child(
                                button("FFmpeg Settings…", "video-ffmpeg-settings").on_click(
                                    move |_, _, cx| {
                                        let _ = setup.update(cx, |app, cx| {
                                            app.open_settings_at(FFMPEG_BINARY.definition.id, cx)
                                        });
                                    },
                                ),
                            )
                        })
                        .child(
                            div().debug_selector(|| "ffmpeg-check-again".into()).child(
                                button("Check Again", "video-check-ffmpeg")
                                    .disabled(checking)
                                    .on_click(move |_, _, cx| {
                                        let _ = retry
                                            .update(cx, |app, cx| app.check_video_tools(true, cx));
                                    }),
                            ),
                        ),
                ),
        )
    }
}
