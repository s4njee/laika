//! A second Library window driven by the main workspace's photo selection.

mod images;
mod placement;

use std::{rc::Rc, sync::Arc, time::Duration};

use gpui_pre::{
    AnyElement, AppContext, ClickEvent, Context, Entity, FocusHandle, IntoElement, ObjectFit,
    Render, RenderImage, ScrollStrategy, Subscription, Task, UniformListScrollHandle, WeakEntity,
    Window, WindowHandle, div, img, prelude::*, px, uniform_list,
};
use mkit::button::{Button, Size, Variant};
use serde_json::{Value, json};

use crate::{
    app::{Laika, Module},
    catalog::{Flag, Photo, PhotoId},
    settings::{DEFAULT_SECOND_WINDOW_MODE, OPEN_SECOND_WINDOW},
    ui::{self, palette, theme},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Loupe,
    Grid,
    Compare,
    Survey,
}

impl Mode {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("loupe", "Loupe"),
        ("grid", "Grid"),
        ("compare", "Compare"),
        ("survey", "Survey"),
    ];

    pub(crate) fn parse(id: &str) -> Option<Self> {
        match id {
            "loupe" => Some(Self::Loupe),
            "grid" => Some(Self::Grid),
            "compare" => Some(Self::Compare),
            "survey" => Some(Self::Survey),
            _ => None,
        }
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Loupe => "loupe",
            Self::Grid => "grid",
            Self::Compare => "compare",
            Self::Survey => "survey",
        }
    }
}

struct Session {
    window: WindowHandle<View>,
    parent: WindowHandle<Laika>,
    _closed: Subscription,
}

#[derive(Default)]
pub(crate) struct State {
    mode: Option<Mode>,
    display: Option<String>,
    session: Option<Session>,
}

impl State {
    pub(crate) fn to_json(&self) -> Value {
        json!({ "mode": self.mode.map(Mode::id), "display": self.display })
    }

    pub(crate) fn restore(&mut self, value: &Value) {
        self.mode = value["mode"].as_str().and_then(Mode::parse);
        self.display = value["display"].as_str().map(str::to_owned);
    }
}

impl Laika {
    pub(crate) fn open_second_at_launch(&mut self, main: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.value(&OPEN_SECOND_WINDOW) {
            self.open_second_window(main, true, cx);
        }
    }

    pub(crate) fn toggle_second_window(&mut self, main: &mut Window, cx: &mut Context<Self>) {
        if self.second_window.session.is_some() {
            self.close_second_window(cx);
        } else {
            self.open_second_window(main, false, cx);
        }
    }

    pub(crate) fn close_second_window(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<WindowHandle<Self>> {
        let Session {
            window,
            parent,
            _closed,
        } = self.second_window.session.take()?;
        drop(_closed);
        // Window-closed observers can update the main workspace too.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
        cx.notify();
        Some(parent)
    }

    pub(crate) fn open_second_window(
        &mut self,
        main: &mut Window,
        extra_only: bool,
        cx: &mut Context<Self>,
    ) {
        if self.safe_mode || self.second_window.session.is_some() {
            return;
        }
        let Some(parent) = main.window_handle().downcast::<Laika>() else {
            return;
        };
        let app = cx.weak_entity();
        let generation = self.generation;
        // Opening a GPUI window paints an initial frame synchronously. Its view reads the
        // main catalog, so create it after the current update returns the catalog to GPUI.
        main.defer(cx, move |main, cx| {
            if let Some(app) = app.upgrade() {
                Self::open_second_window_in(app, generation, parent, main, extra_only, cx);
            }
        });
    }

    fn open_second_window_in(
        app: Entity<Self>,
        generation: u64,
        parent: WindowHandle<Self>,
        main: &mut Window,
        extra_only: bool,
        cx: &mut gpui_pre::App,
    ) {
        let owner = app.read(cx);
        if owner.generation != generation
            || owner.safe_mode
            || owner.second_window.session.is_some()
        {
            return;
        }
        let (current, outputs) = placement::outputs(main, cx);
        let output = placement::choose(
            &outputs,
            current.as_deref(),
            owner.second_window.display.as_deref(),
            extra_only,
        );
        if extra_only && output.is_none() {
            return;
        }
        let mode = owner.second_window.mode.unwrap_or_else(|| {
            Mode::parse(owner.prefs.get(&DEFAULT_SECOND_WINDOW_MODE)).unwrap_or_default()
        });

        let create = |layer: bool, window: &mut Window, cx: &mut gpui_pre::App| {
            #[cfg(target_os = "macos")]
            crate::display::tag_surface(window, None);
            let screen = window.viewport_size();
            let edge = (f32::from(screen.width.max(screen.height)) * window.scale_factor())
                .ceil()
                .clamp(1440., 2560.) as u32;
            cx.new(|cx| {
                View::new(
                    &app,
                    mode,
                    output.map(|o| o.key.clone()),
                    generation,
                    edge,
                    layer,
                    window,
                    cx,
                )
            })
        };
        let normal = |cx: &mut gpui_pre::App| {
            cx.open_window(placement::window_options(output, main), |window, cx| {
                create(false, window, cx)
            })
        };
        #[cfg(target_os = "linux")]
        let opened = if cx.compositor_name() == "Wayland"
            && let Some(output) =
                output.filter(|output| Some(output.key.as_str()) != current.as_deref())
        {
            use gpui_pre::layer_shell::LayerShellNotSupportedError;
            let result = cx.open_window(placement::wayland_options(output, main), |window, cx| {
                create(true, window, cx)
            });
            match result {
                Err(error) if error.is::<LayerShellNotSupportedError>() => normal(cx),
                other => other,
            }
        } else {
            normal(cx)
        };
        #[cfg(target_os = "macos")]
        let opened = normal(cx);

        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                log::warn!("Couldn’t open the second window: {error:#}");
                app.update(cx, |app, cx| {
                    app.show_notice("Couldn’t open the second window.", cx)
                });
                return;
            }
        };
        let owner = app.downgrade();
        let closed = cx.on_window_closed(move |cx, id| {
            if id != window.window_id() {
                return;
            }
            let _ = owner.update(cx, |app, cx| {
                if app
                    .second_window
                    .session
                    .as_ref()
                    .is_some_and(|session| session.window == window)
                {
                    app.second_window.session = None;
                    cx.notify();
                }
            });
        });
        app.update(cx, |app, cx| {
            app.second_window.session = Some(Session {
                window,
                parent,
                _closed: closed,
            });
            if app.second_window.display.is_none()
                && let Some(output) = output
            {
                app.second_window.display = Some(output.key.clone());
                app.save_ui_state();
                app.save_now(cx);
            }
            cx.notify();
        });
    }

    #[cfg(test)]
    pub(crate) fn second_handle(&self) -> Option<WindowHandle<View>> {
        self.second_window
            .session
            .as_ref()
            .map(|session| session.window)
    }
}

struct Tile {
    input: images::Input,
    name: String,
    rating: u8,
    flag: Flag,
    label: Option<usize>,
    thumbnail: Option<Arc<RenderImage>>,
}

impl Tile {
    fn get(app: &Laika, id: PhotoId) -> Option<Self> {
        let photo: &Photo = app.catalog.contains(id).then(|| app.catalog.photo(id))?;
        Some(Self {
            input: images::Input::new(photo),
            name: photo.name.clone(),
            rating: photo.rating,
            flag: photo.flag,
            label: app.catalog.label_index(&photo.label),
            thumbnail: if crate::imaging::space::display() == crate::imaging::space::Target::SRGB {
                app.current_thumb_image(id)
            } else {
                None
            },
        })
    }
}

pub(crate) struct View {
    app: WeakEntity<Laika>,
    generation: u64,
    mode: Mode,
    locked: Option<PhotoId>,
    display: Option<String>,
    // A layer-shell surface stays on its assigned output and already fills it.
    layer: bool,
    focus: FocusHandle,
    edge: u32,
    images: images::Images,
    grid: UniformListScrollHandle,
    grid_selection: Option<PhotoId>,
    _observe_app: Subscription,
    _watch_display: Task<()>,
}

impl View {
    fn new(
        app: &Entity<Laika>,
        mode: Mode,
        display: Option<String>,
        generation: u64,
        edge: u32,
        layer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(app, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        let watch = cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let result = cx.update(|window, cx| {
                    view.update(cx, |view, cx| view.check_display(window, cx))
                });
                if !matches!(result, Ok(Ok(true))) {
                    break;
                }
            }
        });
        Self {
            app: app.downgrade(),
            generation,
            mode,
            locked: None,
            display,
            layer,
            focus,
            edge,
            images: Default::default(),
            grid: Default::default(),
            grid_selection: None,
            _observe_app: observe,
            _watch_display: watch,
        }
    }

    fn check_display(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (current, outputs) = placement::outputs(window, cx);
        if outputs.is_empty()
            || self
                .display
                .as_ref()
                .is_some_and(|key| key.starts_with("x11:"))
                && outputs.iter().all(|output| !output.key.starts_with("x11:"))
        {
            // A temporary loss of the monitor list gives no evidence of a removal.
            return true;
        }
        if self
            .display
            .as_ref()
            .is_some_and(|key| !outputs.iter().any(|output| &output.key == key))
        {
            window.remove_window();
            return false;
        }
        if !self.layer
            && let Some(current) =
                current.filter(|current| outputs.iter().any(|output| &output.key == current))
            && self.display.as_ref() != Some(&current)
        {
            self.display = Some(current.clone());
            self.save(cx, move |state| state.display = Some(current));
        }
        true
    }

    fn save(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut State)) {
        let generation = self.generation;
        let _ = self.app.update(cx, |app, cx| {
            if app.generation == generation {
                edit(&mut app.second_window);
                app.save_ui_state();
                app.save_now(cx);
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn simulate_disconnected_display(&mut self) {
        self.display = Some("disconnected-test-output".into());
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode || self.locked.is_some() {
            self.grid = Default::default();
            self.grid_selection = None;
        }
        self.mode = mode;
        self.locked = None;
        self.save(cx, |state| state.mode = Some(mode));
        cx.notify();
    }

    fn toggle_lock(&mut self, active: Option<PhotoId>, cx: &mut Context<Self>) {
        self.locked = if self.locked.is_some() { None } else { active };
        self.grid_selection = None;
        cx.notify();
    }

    fn select(&self, id: PhotoId, event: &ClickEvent, cx: &mut Context<Self>) {
        if self.locked.is_some() {
            return;
        }
        let _ = self.app.update(cx, |app, cx| {
            if app.generation == self.generation && app.catalog.contains(id) {
                let order = app.visible_order();
                app.click_photo_in_order(id, event.modifiers(), &order, cx);
            }
        });
    }

    fn tile(
        &mut self,
        tile: Tile,
        selected: bool,
        large: bool,
        caption: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let id = tile.input.id;
        let pixels = self.image(&tile.input, large, tile.thumbnail, cx);
        let message = match &pixels {
            Some(Err(_)) => Some("Preview unavailable"),
            None if large => Some("Loading preview…"),
            _ => None,
        };
        div()
            .id(("second-photo", id))
            .debug_selector(move || format!("second-photo-{id}"))
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_hidden()
            .bg(ui::PHOTO_SURROUND)
            .border_2()
            .border_color(if selected { p.text } else { p.border })
            .on_click(cx.listener(move |view, event, _, cx| view.select(id, event, cx)))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(pixels.and_then(Result::ok), |e, pixels| {
                        e.child(
                            div()
                                .debug_selector(move || format!("second-preview-{id}"))
                                .size_full()
                                .child(
                                    img(pixels)
                                        .size_full()
                                        .object_fit(ObjectFit::Contain)
                                        .when(tile.flag == Flag::Rejected, |image| {
                                            image.opacity(ui::REJECTED_OPACITY)
                                        }),
                                ),
                        )
                    })
                    .when_some(message, |e, message| {
                        e.child(div().text_color(ui::PHOTO_TEXT_MUTED).child(message))
                    }),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(7.))
                    .left(px(8.))
                    .right(px(8.))
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .text_color(ui::PHOTO_TEXT)
                    .text_size(px(t.typography.caption))
                    .children(tile.label.map(|index| ui::label_dot(index, 8.0)))
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .px(px(5.))
                            .bg(ui::rgba(0x0a0a0a, 0.78))
                            .child(tile.name),
                    )
                    .when(tile.rating > 0, |e| {
                        e.child("★".repeat(tile.rating as usize))
                    })
                    .when(tile.flag == Flag::Picked, |e| e.child("Picked"))
                    .when(tile.flag == Flag::Rejected, |e| e.child("Rejected")),
            )
            .when_some(caption, |e, caption| {
                e.child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .left(px(8.))
                        .px(px(6.))
                        .bg(ui::rgba(0x0a0a0a, 0.78))
                        .text_color(ui::PHOTO_TEXT)
                        .child(caption),
                )
            })
            .into_any_element()
    }

    fn grid(
        &mut self,
        app: Entity<Laika>,
        ids: Rc<[PhotoId]>,
        active: Option<PhotoId>,
        columns: usize,
        row_height: gpui_pre::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if ids.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child("No photos in this source")
                .into_any_element();
        }
        let large = self.mode == Mode::Survey && ids.len() <= 4;
        if self.grid_selection != active {
            self.grid_selection = active;
            if let Some(index) = active.and_then(|id| ids.iter().position(|&item| item == id)) {
                self.grid
                    .scroll_to_item(index / columns, ScrollStrategy::Nearest);
            }
        }
        uniform_list(
            "second-grid",
            ids.len().div_ceil(columns),
            cx.processor(move |view, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|row| {
                    let tiles: Vec<_> = {
                        let app = app.read(cx);
                        ids.iter()
                            .skip(row * columns)
                            .take(columns)
                            .filter_map(|&id| Tile::get(app, id))
                            .collect()
                    };
                    div().flex().h(row_height).gap(px(6.)).pb(px(6.)).children(
                        tiles.into_iter().map(|tile| {
                            let selected = Some(tile.input.id) == active;
                            view.tile(tile, selected, large, None, cx)
                        }),
                    )
                })
                .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.grid)
        .flex_1()
        .min_h(px(0.))
        .into_any_element()
    }
}

fn fullscreen(window: &Window) -> bool {
    window.is_fullscreen() || window.is_simple_fullscreen()
}

fn toggle_fullscreen(window: &Window) {
    #[cfg(target_os = "macos")]
    if !window.is_fullscreen() {
        window.toggle_simple_fullscreen();
        return;
    }
    window.toggle_fullscreen();
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(owner) = self.app.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        if app.generation != self.generation {
            return div().into_any_element();
        }
        let active = app.has_photos().then_some(app.selected);
        self.locked = self.locked.filter(|&id| app.catalog.contains(id));
        let shown = self.locked.or(active);
        let mode = if self.locked.is_some() {
            Mode::Loupe
        } else {
            self.mode
        };
        let body = match (mode, shown) {
            (_, None) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child("No photo selected")
                .into_any_element(),
            (Mode::Loupe, Some(id)) => {
                let tile = Tile::get(app, id).expect("shown photo exists");
                self.tile(tile, false, true, None, cx)
            }
            (Mode::Compare, Some(id)) => {
                let pair = app
                    .review
                    .compare
                    .filter(|_| app.module == Module::Library && app.in_compare());
                let pair = pair.or_else(|| {
                    let selected = app.selected_photos();
                    let candidate =
                        selected
                            .iter()
                            .copied()
                            .find(|&other| id != other)
                            .or_else(|| {
                                let order = app.visible_order();
                                let at = order.iter().position(|&other| id == other)?;
                                at.checked_sub(1)
                                    .and_then(|index| order.get(index))
                                    .or_else(|| order.get(at + 1))
                                    .copied()
                            });
                    candidate.map(|candidate| (candidate, id))
                });
                let ids = pair.map_or_else(|| vec![id], |(a, b)| vec![a, b]);
                let tiles: Vec<_> = ids.iter().filter_map(|&id| Tile::get(app, id)).collect();
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .gap(px(6.))
                    .children(tiles.into_iter().enumerate().map(|(index, tile)| {
                        let selected = Some(tile.input.id) == active;
                        self.tile(
                            tile,
                            selected,
                            true,
                            pair.map(|_| ["Select", "Candidate"][index]),
                            cx,
                        )
                    }))
                    .into_any_element()
            }
            (Mode::Survey, Some(id)) => {
                let mut ids = app.selected_photos();
                if ids.is_empty() {
                    ids.push(id);
                }
                let columns = (ids.len() as f32).sqrt().ceil().clamp(1., 8.) as usize;
                let height = px(((f32::from(window.viewport_size().height) - 62.)
                    / ids.len().div_ceil(columns) as f32)
                    .max(146.));
                self.grid(owner, Rc::from(ids), active, columns, height, cx)
            }
            (Mode::Grid, Some(_)) => {
                let ids = app.visible_order();
                let columns = (f32::from(window.viewport_size().width) / 170.)
                    .floor()
                    .clamp(1., 12.) as usize;
                self.grid(owner, ids, active, columns, px(142.), cx)
            }
        };
        let button = |label| Button::new(label).size(Size::Small).variant(Variant::Ghost);
        div()
            .id("second-window")
            .debug_selector(|| "second-window".into())
            .key_context("SecondWindow")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.surface)
            .on_key_down(
                cx.listener(|_, event: &gpui_pre::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        if fullscreen(window) {
                            toggle_fullscreen(window);
                        } else {
                            window.remove_window();
                        }
                        cx.stop_propagation();
                    }
                }),
            )
            .child(
                div()
                    .flex_none()
                    .min_h(px(42.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .children(Mode::OPTIONS.iter().map(|&(id, title)| {
                        let choice = Mode::parse(id).expect("registered second window mode");
                        div()
                            .debug_selector(move || format!("second-mode-{id}"))
                            .child(
                                Button::new(title)
                                    .size(Size::Small)
                                    .variant(if choice == mode {
                                        Variant::Outline
                                    } else {
                                        Variant::Ghost
                                    })
                                    .id(ui::id(&format!("second-{id}")))
                                    .on_click(
                                        cx.listener(move |view, _, _, cx| {
                                            view.set_mode(choice, cx)
                                        }),
                                    ),
                            )
                    }))
                    .child(div().flex_1())
                    .child(
                        div().debug_selector(|| "second-lock".into()).child(
                            button(if self.locked.is_some() {
                                "Follow selection"
                            } else {
                                "Lock to photo"
                            })
                            .id(ui::id("second-lock"))
                            .disabled(active.is_none() && self.locked.is_none())
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.toggle_lock(active, cx)),
                            ),
                        ),
                    )
                    .when(!self.layer, |e| {
                        e.child(
                            button(if fullscreen(window) {
                                "Exit full screen"
                            } else {
                                "Full screen"
                            })
                            .id(ui::id("second-fullscreen"))
                            .on_click(|_, window, _| toggle_fullscreen(window)),
                        )
                    })
                    .child(
                        button("Close")
                            .id(ui::id("second-close"))
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
            .child(body)
            .into_any_element()
    }
}
