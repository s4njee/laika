use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui_pre::{
    Context, FocusHandle, KeyDownEvent, ObjectFit, Render, RenderImage, WeakEntity, Window, div,
    img, prelude::*, px, rgb,
};
use mkit::button::{Button, Variant};

use crate::{app::Laika, catalog::PhotoId, display, export::Item, ui};

pub(crate) struct Loupe {
    app: WeakEntity<Laika>,
    focus: FocusHandle,
    folder: String,
    follow: bool,
    offline: bool,
    received: usize,
    edge: u32,
    latest: Option<Arc<Item>>,
    wanted: Option<Arc<Item>>,
    current: Option<Frame>,
    loading: bool,
    cancel: Arc<AtomicBool>,
}

struct Frame {
    photo: Option<PhotoId>,
    name: String,
    image: Result<Arc<RenderImage>, String>,
}

impl Drop for Loupe {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Loupe {
    pub(super) fn new(
        app: WeakEntity<Laika>,
        folder: String,
        follow: bool,
        edge: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            app,
            focus,
            folder,
            follow,
            offline: false,
            received: 0,
            edge,
            latest: None,
            wanted: None,
            current: None,
            loading: false,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn receive(&mut self, item: Item, count: usize, cx: &mut Context<Self>) {
        self.received += count;
        self.latest = Some(Arc::new(item));
        if self.follow || (self.current.is_none() && self.wanted.is_none()) {
            self.wanted = self.latest.clone();
            self.prepare(cx);
        }
        cx.notify();
    }

    pub(super) fn set_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        if self.offline != offline {
            self.offline = offline;
            cx.notify();
        }
    }

    fn toggle_follow(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        if self.follow {
            self.wanted = self.latest.clone();
            self.prepare(cx);
        } else if self.current.is_some() {
            self.wanted = None;
        }
        let follow = self.follow;
        let app = self.app.clone();
        let window = window.window_handle().window_id();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.tether_follow(window, follow, cx));
        });
        cx.notify();
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.wanted.as_ref().cloned() else {
            return;
        };
        if self.loading
            || self
                .current
                .as_ref()
                .is_some_and(|frame| frame.photo == item.photo)
        {
            return;
        }
        self.loading = true;
        let cancel = self.cancel.clone();
        let edge = self.edge;
        let render = cx.background_executor().spawn(async move {
            let image = display::render_photo_frame(&item, edge, &cancel);
            Frame {
                photo: item.photo,
                name: item.name.clone(),
                image,
            }
        });
        cx.spawn(async move |loupe, cx| {
            let next = render.await;
            let _ = loupe.update(cx, |loupe, cx| {
                loupe.loading = false;
                if loupe
                    .wanted
                    .as_ref()
                    .is_some_and(|item| item.photo == next.photo)
                {
                    if let Some(Frame { image: Ok(old), .. }) = loupe.current.replace(next) {
                        cx.drop_image(old, None);
                    }
                }
                loupe.prepare(cx);
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn displayed(&self) -> Option<(&str, bool)> {
        self.current
            .as_ref()
            .map(|frame| (frame.name.as_str(), frame.image.is_ok()))
    }
}

impl Render for Loupe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = ui::palette(cx);
        let (image, message) = match &self.current {
            Some(frame) => match &frame.image {
                Ok(image) => (Some(image.clone()), None),
                Err(error) => (None, Some(format!("Couldn’t open {}. {error}", frame.name))),
            },
            None if self.loading => (None, Some("Preparing capture…".into())),
            None if self.offline => (None, Some("The session folder is unavailable.".into())),
            None => (
                None,
                Some("Waiting for photos from the camera utility…".into()),
            ),
        };
        let footer = self.current.as_ref().map_or_else(
            || format!("{} · {} captured", self.folder, self.received),
            |frame| format!("{} · {} captured", frame.name, self.received),
        );
        div()
            .id("tether-loupe")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|viewer, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => window.remove_window(),
                    "space" if !event.is_held => viewer.toggle_follow(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
                window.prevent_default();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x141414))
            .text_color(rgb(0xe8e8e8))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .children(
                        image.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
                    )
                    .children(message.map(|message| div().p(px(24.)).text_center().child(message))),
            )
            .child(
                div()
                    .flex_none()
                    .bg(palette.elevated)
                    .text_color(palette.text)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(footer))
                    .when(self.offline, |row| {
                        row.child(
                            div()
                                .text_color(palette.text_muted)
                                .child("Folder unavailable"),
                        )
                    })
                    .child(
                        div().debug_selector(|| "tether-follow".into()).child(
                            Button::new(if self.follow {
                                "Pause Following"
                            } else {
                                "Follow Newest"
                            })
                            .variant(Variant::Outline)
                            .id(ui::id("tether-follow"))
                            .on_click(cx.listener(
                                |viewer, _, window, cx| {
                                    window.focus(&viewer.focus, cx);
                                    viewer.toggle_follow(window, cx);
                                },
                            )),
                        ),
                    )
                    .child(
                        div().debug_selector(|| "tether-stop".into()).child(
                            Button::new("End Session")
                                .variant(Variant::Outline)
                                .id(ui::id("tether-stop"))
                                .on_click(|_, window, _| window.remove_window()),
                        ),
                    ),
            )
    }
}
