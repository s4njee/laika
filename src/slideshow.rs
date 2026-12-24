//! A full-screen player for the Library source, with a bounded frame cache.

mod setup;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod clips;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui_pre::{
    Context, FocusHandle, KeyDownEvent, MouseMoveEvent, ObjectFit, Render, RenderImage, Task,
    Window, div, img, prelude::*, px, rgb,
};
use mkit::button::{Button, Variant};

use crate::{
    app::{Laika, Module},
    catalog::PhotoId,
    export::Item,
    ui,
};

const FADE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy)]
struct Options {
    duration: Duration,
    fade: bool,
    background: u32,
    caption: Caption,
    repeat: bool,
}

#[derive(Clone, Copy)]
enum Caption {
    Off,
    Caption,
    Title,
    Filename,
    Date,
}

impl Caption {
    fn text(self, item: &Item) -> Option<String> {
        let text = match self {
            Self::Off => return None,
            Self::Caption => item.fields.caption.clone(),
            Self::Title => item.fields.title.clone(),
            Self::Filename => item.name.clone(),
            Self::Date => item
                .capture_date
                .map(|date| item.date_order.date(date))
                .unwrap_or_default(),
        };
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!line.is_empty()).then_some(line)
    }
}

impl Laika {
    fn slideshow_photos(&self) -> impl Iterator<Item = PhotoId> + '_ {
        let order = self.selectable_order();
        (0..order.len())
            .map(move |index| order[index])
            .filter(|&id| {
                let photo = self.catalog.photo(id);
                if cfg!(any(target_os = "macos", target_os = "linux")) {
                    photo.exif.video.is_some() || !photo.origin.path().is_some_and(crate::video::is_clip)
                } else {
                    photo.exif.video.is_none() && !photo.origin.path().is_some_and(crate::video::is_clip)
                }
            })
    }

    pub(crate) fn can_play_slideshow(&self) -> bool {
        self.module != Module::Album && self.slideshow_photos().next().is_some()
    }
}

struct Slide {
    index: usize,
    pixels: Result<Arc<RenderImage>, String>,
}

impl Slide {
    fn image(&self) -> Option<Arc<RenderImage>> {
        self.pixels.as_ref().ok().cloned()
    }
}

pub(crate) struct Player {
    photos: Arc<[Item]>,
    options: Options,
    edge: u32,
    focus: FocusHandle,
    wanted: usize,
    current: Option<Slide>,
    ready: Option<Slide>,
    fading: Option<(Slide, Instant)>,
    loading: bool,
    playing: bool,
    ended: bool,
    show_controls: bool,
    remaining: Duration,
    clock: Option<(Instant, Task<()>)>,
    cancel: Arc<AtomicBool>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    clip: clips::State,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Player {
    #[cfg(test)]
    pub(crate) fn displayed_slide(&self) -> Option<(&str, bool)> {
        self.current
            .as_ref()
            .map(|slide| (self.photos[slide.index].name.as_str(), slide.pixels.is_ok()))
    }

    fn new(
        photos: Arc<[Item]>,
        options: Options,
        edge: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut player = Self {
            photos,
            options,
            edge,
            focus,
            wanted: 0,
            current: None,
            ready: None,
            fading: None,
            loading: false,
            playing: true,
            ended: false,
            show_controls: false,
            remaining: options.duration,
            clock: None,
            cancel: Arc::new(AtomicBool::new(false)),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            clip: Default::default(),
        };
        player.prepare(cx);
        player
    }

    fn neighbor(&self, direction: isize) -> Option<usize> {
        let len = self.photos.len();
        let next = self
            .wanted
            .checked_add_signed(direction)
            .filter(|&index| index < len);
        next.or_else(|| {
            (self.options.repeat && len > 1).then_some(if direction > 0 { 0 } else { len - 1 })
        })
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let next = if self
            .current
            .as_ref()
            .is_some_and(|slide| slide.index == self.wanted)
        {
            self.neighbor(1)
        } else {
            Some(self.wanted)
        };
        let Some(index) =
            next.filter(|&index| self.ready.as_ref().is_none_or(|slide| slide.index != index))
        else {
            return;
        };
        self.loading = true;
        let photos = self.photos.clone();
        let cancel = self.cancel.clone();
        let edge = self.edge;
        let render = cx.background_executor().spawn(async move {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if photos[index].clip.is_some() {
                return clips::poster(&photos[index], edge);
            }
            crate::display::render_photo_frame(&photos[index], edge, &cancel)
        });
        cx.spawn(async move |player, cx| {
            let pixels = render.await;
            let _ = player.update(cx, |player, cx| {
                player.loading = false;
                let slide = Slide { index, pixels };
                if player.wanted == index {
                    player.present(slide, cx);
                } else if player
                    .current
                    .as_ref()
                    .is_some_and(|slide| slide.index == player.wanted)
                    && player.neighbor(1) == Some(index)
                {
                    player.ready = Some(slide);
                }
                player.prepare(cx);
            });
        })
        .detach();
    }

    fn present(&mut self, slide: Slide, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        { self.clip = Default::default(); }
        if let Some((old, _)) = self.fading.take() {
            if let Ok(image) = old.pixels {
                cx.drop_image(image, None);
            }
        }
        if let Some(old) = self.current.replace(slide) {
            if self.options.fade
                && old.pixels.is_ok()
                && self
                    .current
                    .as_ref()
                    .is_some_and(|slide| slide.pixels.is_ok())
            {
                self.fading = Some((old, cx.background_executor().now()));
            } else if let Ok(image) = old.pixels {
                cx.drop_image(image, None);
            }
        }
        self.remaining = self.options.duration;
        self.arm(cx);
        cx.notify();
    }

    fn arm(&mut self, cx: &mut Context<Self>) {
        if !self.playing
            || self
                .current
                .as_ref()
                .is_none_or(|slide| slide.index != self.wanted)
        {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.photos[self.wanted].clip.is_some() && !self.clip.failed {
            self.play_clip(cx);
            return;
        }
        if self.options.repeat && self.photos.len() == 1 {
            return;
        }
        let executor = cx.background_executor();
        let deadline = executor.now() + self.remaining;
        let timer = executor.timer(self.remaining);
        let task = cx.spawn(async move |player, cx| {
            timer.await;
            let _ = player.update(cx, |player, cx| {
                player.clock = None;
                player.advance(cx);
            });
        });
        self.clock = Some((deadline, task));
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.neighbor(1).or_else(|| self.options.repeat.then_some(0)) {
            self.go_to(index, cx);
        } else {
            self.ended = true;
            self.playing = false;
            cx.notify();
        }
    }

    fn go_to(&mut self, index: usize, cx: &mut Context<Self>) {
        self.clock = None;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        { self.clip = Default::default(); }
        self.wanted = index;
        self.ended = false;
        if self
            .ready
            .as_ref()
            .is_some_and(|slide| slide.index == index)
        {
            let slide = self.ready.take().expect("prepared slide");
            self.present(slide, cx);
        } else if self
            .current
            .as_ref()
            .is_some_and(|slide| slide.index == index)
        {
            self.remaining = self.options.duration;
            self.arm(cx);
        }
        self.prepare(cx);
        cx.notify();
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        if let Some(index) = self.neighbor(direction) {
            self.go_to(index, cx);
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.playing = !self.playing;
        if self.playing {
            if self.ended {
                self.go_to(0, cx);
            } else {
                self.arm(cx);
            }
        } else {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            { self.clip.task = None; }
            if let Some((deadline, _)) = self.clock.take() {
                self.remaining = deadline.saturating_duration_since(cx.background_executor().now());
            }
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "space" if !event.is_held => self.toggle(cx),
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        if self
            .fading
            .as_ref()
            .is_some_and(|(_, start)| now.duration_since(*start) >= FADE)
            && let Some((old, _)) = self.fading.take()
            && let Ok(image) = old.pixels
        {
            cx.drop_image(image, Some(window));
        }
        let (slide, opacity) = if let Some((old, start)) = &self.fading {
            let phase = now.duration_since(*start).as_secs_f32() / FADE.as_secs_f32();
            window.request_animation_frame();
            if phase < 0.5 {
                (Some(old), 1.0 - phase * 2.0)
            } else {
                (self.current.as_ref(), phase * 2.0 - 1.0)
            }
        } else {
            (self.current.as_ref(), 1.0)
        };
        let caption = slide.and_then(|slide| self.options.caption.text(&self.photos[slide.index]));
        let status = match slide {
            Some(Slide {
                index,
                pixels: Err(error),
            }) => Some(format!(
                "Couldn’t show {}. {error}",
                self.photos[*index].name
            )),
            None => Some("Preparing slideshow…".into()),
            _ => None,
        };
        let light = self.options.background == 0xf4f4f4;
        let ink = rgb(if light { 0x191919 } else { 0xf4f4f4 });
        let controls = ui::palette(cx);
        let controls_visible = self.show_controls || !self.playing || status.is_some();
        let play_label = if self.ended {
            "Replay"
        } else if self.playing {
            "Pause"
        } else {
            "Play"
        };
        let track = self.focus.clone();
        div()
            .id("slideshow-player")
            .track_focus(&track)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|player, event: &MouseMoveEvent, _, cx| {
                let show = event.position.y < px(72.);
                if player.show_controls != show {
                    player.show_controls = show;
                    cx.notify();
                }
            }))
            .on_mouse_exit(cx.listener(|player, _, _, cx| {
                if player.show_controls {
                    player.show_controls = false;
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .bg(rgb(self.options.background))
            .text_color(ink)
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .opacity(opacity)
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(
                                slide.and_then(Slide::image).map(|image| {
                                    img(image).size_full().object_fit(ObjectFit::Contain)
                                }),
                            )
                            .children(status.map(|text| {
                                div().max_w(px(640.)).px(px(32.)).text_center().child(text)
                            })),
                    )
                    .when(!matches!(self.options.caption, Caption::Off), |slides| {
                        slides.child(
                            div()
                                .flex_none()
                                .h(px(46.))
                                .px(px(32.))
                                .py(px(12.))
                                .text_size(px(18.))
                                .text_center()
                                .truncate()
                                .child(caption.unwrap_or_default()),
                        )
                    }),
            )
            .when(controls_visible, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(px(12.))
                        .right(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(6.))
                        .p(px(4.))
                        .bg(controls.elevated)
                        .text_color(controls.text)
                        .child(div().px(px(8.)).child(format!(
                            "{} / {}",
                            self.wanted + 1,
                            self.photos.len()
                        )))
                        .child(
                            Button::new("Previous")
                                .id(ui::id("slideshow-previous"))
                                .variant(Variant::Ghost)
                                .disabled(self.neighbor(-1).is_none())
                                .on_click(cx.listener(|player, _, _, cx| player.step(-1, cx))),
                        )
                        .child(
                            Button::new(play_label)
                                .id(ui::id("slideshow-toggle"))
                                .variant(Variant::Ghost)
                                .on_click(cx.listener(|player, _, _, cx| player.toggle(cx))),
                        )
                        .child(
                            Button::new("Next")
                                .id(ui::id("slideshow-next"))
                                .variant(Variant::Ghost)
                                .disabled(self.neighbor(1).is_none())
                                .on_click(cx.listener(|player, _, _, cx| player.step(1, cx))),
                        )
                        .child(
                            Button::new("Close")
                                .id(ui::id("slideshow-close"))
                                .variant(Variant::Ghost)
                                .on_click(|_, window, _| window.remove_window()),
                        ),
                )
            })
    }
}
