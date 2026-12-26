use std::{sync::Arc, time::Duration};

use gpui_pre::{AppContext, Context, Entity, Render, WeakEntity, Window, div, prelude::*, px};
use mkit::{
    button::Button,
    checkbox::Checkbox,
    dialog::{Dialog, OpenChanged},
    form_layout::{FormLayout, FormRow},
    scrubbable_number_field::ScrubbableNumberField,
    select::{OptionItem, Select},
};

use crate::{
    app::{Laika, Module},
    display::photo_window::{self, PhotoWindow},
    export::Item,
    settings::{
        Prefs, SLIDESHOW_BACKGROUND, SLIDESHOW_CAPTION, SLIDESHOW_DURATION, SLIDESHOW_LOOP,
        SLIDESHOW_TRANSITION,
    },
    ui::{self, palette, theme},
};

use super::{Caption, Options, Player};

const TRANSITIONS: &[(&str, &str)] = &[("cut", "Cut"), ("fade", "Fade")];
const BACKGROUNDS: &[(&str, &str)] = &[
    ("black", "Black"),
    ("gray", "Dark gray"),
    ("white", "White"),
];
const CAPTIONS: &[(&str, &str)] = &[
    ("none", "Off"),
    ("caption", "Caption"),
    ("title", "Title"),
    ("filename", "Filename"),
    ("date", "Capture date"),
];

struct Setup {
    app: WeakEntity<Laika>,
    photos: Arc<[Item]>,
    duration: Entity<ScrubbableNumberField>,
    transition: Entity<Select>,
    background: Entity<Select>,
    caption: Entity<Select>,
    repeat: Entity<Checkbox>,
    error: Option<String>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    _video_change: Option<gpui_pre::Subscription>,
}

impl Laika {
    pub(crate) fn open_slideshow(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_dialog.is_some() || self.module == Module::Album {
            return;
        }
        if let Some(window) = self.slideshow_window.take() {
            if window
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.slideshow_window = Some(window);
                return;
            }
        }
        let photos: Arc<[Item]> = self
            .slideshow_photos()
            .map(|id| {
                let mut item = Item::of(self.catalog.photo(id));
                item.date_order = self.prefs.region().order;
                item
            })
            .collect::<Vec<_>>()
            .into();
        if photos.is_empty() {
            return;
        }
        let app = cx.weak_entity();
        let panel = cx.new(|cx| Setup::new(app, photos, &self.prefs, cx));
        let dialog = cx.new(|_| {
            Dialog::with_content("Slideshow", move || panel.clone()).return_focus_to(&self.focus)
        });
        let close = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.slideshow_dialog = None;
                cx.notify();
            }
        });
        self.slideshow_dialog = Some((dialog, close));
        cx.notify();
    }
}

impl Setup {
    fn new(
        app: WeakEntity<Laika>,
        photos: Arc<[Item]>,
        prefs: &Prefs,
        cx: &mut Context<Self>,
    ) -> Self {
        let select = |label, choices: &[(&str, &str)], value, cx: &mut Context<Self>| {
            cx.new(|_| {
                Select::new(
                    label,
                    choices
                        .iter()
                        .map(|&(id, label)| OptionItem::new(id, label))
                        .collect(),
                    Some(value),
                )
            })
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let video_change = app.upgrade().map(|app| cx.observe(&app, |_, _, cx| cx.notify()));
        Self {
            app,
            photos,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            _video_change: video_change,
            duration: cx.new(|_| {
                ScrubbableNumberField::new(f64::from(*prefs.get(&SLIDESHOW_DURATION)))
                    .label("Seconds per photo")
                    .bounds(Some(1.0), Some(60.0))
                    .step(1.0)
            }),
            transition: select(
                "Transition",
                TRANSITIONS,
                prefs.get(&SLIDESHOW_TRANSITION).clone(),
                cx,
            ),
            background: select(
                "Background",
                BACKGROUNDS,
                prefs.get(&SLIDESHOW_BACKGROUND).clone(),
                cx,
            ),
            caption: select(
                "Caption",
                CAPTIONS,
                prefs.get(&SLIDESHOW_CAPTION).clone(),
                cx,
            ),
            repeat: cx.new(|_| Checkbox::new("Loop slideshow", *prefs.get(&SLIDESHOW_LOOP))),
            error: None,
        }
    }

    fn play(&mut self, parent: &mut Window, cx: &mut Context<Self>) {
        let duration = self.duration.read(cx).value().round().clamp(1.0, 60.0) as u8;
        let transition = self
            .transition
            .read(cx)
            .value()
            .unwrap_or("fade")
            .to_owned();
        let background = self
            .background
            .read(cx)
            .value()
            .unwrap_or("black")
            .to_owned();
        let caption = self.caption.read(cx).value().unwrap_or("none").to_owned();
        let repeat = self.repeat.read(cx).is_checked();
        let result = self.app.update(cx, |app, cx| {
            let options = Options {
                duration: Duration::from_secs(duration.into()),
                fade: transition == "fade" && !cx.reduce_motion(),
                background: match background.as_str() {
                    "gray" => 0x303030,
                    "white" => 0xf4f4f4,
                    _ => 0x000000,
                },
                caption: match caption.as_str() {
                    "caption" => Caption::Caption,
                    "title" => Caption::Title,
                    "filename" => Caption::Filename,
                    "date" => Caption::Date,
                    _ => Caption::Off,
                },
                repeat,
            };
            let player =
                photo_window::open(PhotoWindow::Slideshow, parent, cx, |window, cx, edge| {
                    cx.new(|cx| Player::new(self.photos.clone(), options, edge, window, cx))
                })?;
            app.slideshow_window = Some(player);
            app.slideshow_dialog = None;
            parent.focus(&app.focus, cx);
            app.change_preferences(cx, |prefs| {
                prefs.set(&SLIDESHOW_DURATION, duration);
                prefs.set(&SLIDESHOW_TRANSITION, transition);
                prefs.set(&SLIDESHOW_BACKGROUND, background);
                prefs.set(&SLIDESHOW_CAPTION, caption);
                prefs.set(&SLIDESHOW_LOOP, repeat);
            });
            cx.notify();
            gpui_pre::Result::Ok(())
        });
        if let Err(error) = result.and_then(|result| result) {
            self.error = Some(format!("Couldn’t open the slideshow. {error}"));
            cx.notify();
        }
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spacing = px(theme(cx).spacing.medium);
        let muted = palette(cx).text_muted;
        let clips = self.photos.iter().filter(|item| item.clip.is_some()).count();
        let stills = self.photos.len() - clips;
        let count = match (stills, clips) {
            (1, 0) => "1 photo in this source".into(),
            (_, 0) => format!("{stills} photos in this source"),
            (0, 1) => "1 clip in this source".into(),
            (0, _) => format!("{clips} clips in this source"),
            _ => format!("{} items in this source", self.photos.len()),
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let video_status = (clips > 0).then(|| {
            use crate::video::{Tool, availability};
            let needs: &[Tool] = if self.photos.iter().any(|item| item.clip.is_some_and(|(info, _)| info.audio)) {
                &[Tool::Ffmpeg, Tool::Ffplay]
            } else {
                &[Tool::Ffmpeg]
            };
            availability::notice(self.app.clone(), needs, false, cx)
        }).flatten();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let video_status: Option<gpui_pre::Div> = None;
        div()
            .w(px(376.))
            .flex()
            .flex_col()
            .gap(spacing)
            .child(div().text_color(muted).child(count))
            .children(video_status)
            .child(
                FormLayout::new()
                    .compact(true)
                    .label_width(118.)
                    .row(FormRow::new("Seconds per photo", self.duration.clone()))
                    .row(FormRow::new("Transition", self.transition.clone()))
                    .row(FormRow::new("Background", self.background.clone()))
                    .row(FormRow::new("Caption", self.caption.clone()))
                    .row(FormRow::new("", self.repeat.clone())),
            )
            .child(
                div()
                    .text_color(muted)
                    .child("Space to pause, arrow keys to step, Esc to close."),
            )
            .children(self.error.clone())
            .child(
                div().flex().justify_end().child(
                    div().debug_selector(|| "slideshow-play".into()).child(
                        Button::new("Play Slideshow")
                            .id(ui::id("slideshow-play"))
                            .on_click(cx.listener(|setup, _, window, cx| setup.play(window, cx))),
                    ),
                ),
            )
    }
}
