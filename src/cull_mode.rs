//! A keyboard-first Library session over a stable snapshot of the current source.

mod focus;

use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_pre::{
    Bounds, Context, IntoElement, MouseMoveEvent, ObjectFit, Pixels, Stateful, Window, canvas, div,
    img, prelude::*, px,
};
use mkit::button::{Button, Size, Variant};

use crate::{
    app::{Laika, LibraryView, Module},
    catalog::{Flag, Photo, PhotoId, Source},
    filter::LibraryFilter,
    settings::{AUTO_ADVANCE, REPEAT_RATING_CLEARS},
    shortcuts::{self, Command},
    ui::{self, label_dot},
};

const BURST_GAP_SECONDS: u64 = 2;
const STRIP_PITCH: f32 = 78.0;

#[derive(Default)]
pub(crate) struct CullMode {
    session: Option<Session>,
    focus: focus::Inset,
}

struct Session {
    generation: u64,
    source: Source,
    order: Vec<PhotoId>,
    groups: Vec<Range<usize>>,
    cursor: usize,
    summary: bool,
    entered_fullscreen: bool,
    show_focus: bool,
    pointer: Option<(u16, u16)>,
    pane: Rc<Cell<Option<(Bounds<Pixels>, f32)>>>,
    counts: Cell<Option<(u64, Counts)>>,
}

impl Session {
    fn group(&self) -> Range<usize> {
        self.groups[self
            .groups
            .partition_point(|group| group.end <= self.cursor)]
        .clone()
    }

    fn select(&mut self, index: usize) {
        if self.cursor != index {
            self.cursor = index;
            self.pointer = None;
            self.pane.set(None);
        }
    }
}

#[derive(Clone, Copy)]
enum Decision {
    Flag(Flag),
    Rating(u8),
    Label(usize),
    Keeper,
}

#[derive(Clone, Copy)]
enum Finish {
    Done,
    Rejects,
    Stack,
}

#[derive(Clone, Copy, Default)]
struct Counts {
    kept: usize,
    rejected: usize,
    undecided: usize,
}

impl Counts {
    fn text(&self) -> String {
        format!(
            "{} kept · {} rejected · {} undecided",
            self.kept, self.rejected, self.undecided
        )
    }
}

impl Laika {
    pub(crate) fn can_cull(&self) -> bool {
        self.module == Module::Library
            && !self.safe_mode
            && self.review.preview.is_none()
            && !self.visible_order().is_empty()
    }

    pub(crate) fn start_cull_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled_commands(cx).contains(&Command::CullMode) {
            cx.propagate();
            return;
        }
        let order = self.order_before_stacks(&self.library_query());
        let burst_candidates: Vec<_> = order
            .iter()
            .copied()
            .filter(|&id| {
                let photo = self.catalog.photo(id);
                !photo.is_virtual_copy() && photo.exif.video.is_none()
            })
            .collect();
        // Use the same capture-time grouping as Auto-Stack, on a copy of the existing stacks.
        let mut stacks = self.catalog.stacks.clone();
        stacks.group_by_time(&self.catalog, &burst_candidates, BURST_GAP_SECONDS);
        let mut queue = Vec::with_capacity(order.len());
        let groups = stacks
            .review_groups(&order)
            .into_iter()
            .map(|members| {
                let start = queue.len();
                queue.extend(members);
                start..queue.len()
            })
            .collect();
        if queue.is_empty() {
            return;
        }
        self.stop_keyword_painter(cx);
        let cursor = queue
            .iter()
            .position(|&id| id == self.selected)
            .unwrap_or(0);
        let entered_fullscreen = !window.is_fullscreen() && !window.is_simple_fullscreen();
        self.cull_mode.session = Some(Session {
            generation: self.generation,
            source: self.source.clone(),
            order: queue,
            groups,
            cursor,
            summary: false,
            entered_fullscreen,
            show_focus: false,
            pointer: None,
            pane: Rc::default(),
            counts: Cell::default(),
        });
        if entered_fullscreen {
            toggle_fullscreen(window);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cull_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.cull_mode.session.as_mut() else {
            return;
        };
        if session.summary {
            self.finish_cull_mode(Finish::Done, window, cx);
            return;
        }
        session.summary = true;
        if std::mem::take(&mut session.entered_fullscreen) && is_fullscreen(window) {
            toggle_fullscreen(window);
        }
        self.cull_mode.focus.clear(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn finish_cull_mode(&mut self, finish: Finish, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.cull_mode.session.take() else {
            return;
        };
        if session.entered_fullscreen && is_fullscreen(window) {
            toggle_fullscreen(window);
        }
        self.cull_mode.focus.clear(cx);
        if session.generation == self.generation
            && session.source == self.source
            && self.module == Module::Library
        {
            if let Finish::Rejects = finish {
                self.set_library_view(LibraryView::Grid, cx);
                self.set_filter(
                    LibraryFilter {
                        attribute_on: true,
                        flags: [false, false, true],
                        ..LibraryFilter::default()
                    },
                    cx,
                );
            }
            let id = session.order[session.cursor];
            let visible = self.visible_order();
            let cover = || self.stack_tile(id).map(|tile| tile.cover);
            let selected = visible
                .contains(&id)
                .then_some(id)
                .or_else(|| cover().filter(|id| visible.contains(id)))
                .or_else(|| visible.first().copied());
            if let Some(id) = selected {
                self.select(id, cx);
            }
            if let Finish::Stack = finish {
                self.stack_cull_remainders(
                    session
                        .groups
                        .into_iter()
                        .map(|group| session.order[group].to_vec()),
                    cx,
                );
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cull_select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self.cull_mode.session.as_mut() else {
            return;
        };
        if session
            .order
            .get(index)
            .is_some_and(|&id| self.catalog.contains(id))
        {
            session.select(index);
            cx.notify();
        }
    }

    fn cull_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(session) = self.cull_mode.session.as_ref() else {
            return;
        };
        let next = if forward {
            (session.cursor + 1..session.order.len())
                .find(|&i| self.catalog.contains(session.order[i]))
        } else {
            (0..session.cursor)
                .rev()
                .find(|&i| self.catalog.contains(session.order[i]))
        };
        if let Some(next) = next {
            self.cull_select(next, cx);
        }
    }

    fn cull_decide(&mut self, decision: Decision, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.cull_mode.session.as_ref() else {
            return;
        };
        let id = session.order[session.cursor];
        if !self.catalog.contains(id) {
            return;
        }
        let advance = self
            .prefs
            .value(&AUTO_ADVANCE)
            .enabled(window.capslock().on);
        let start = if matches!(decision, Decision::Keeper) {
            session.group().end
        } else {
            session.cursor + 1
        };
        let next = (start..session.order.len()).find(|&i| self.catalog.contains(session.order[i]));
        match decision {
            Decision::Flag(flag) => {
                self.mark_photos(&[id], "flag", None, cx, |photo| photo.flag = flag);
            }
            Decision::Rating(rating) => {
                let toggle = self.prefs.value(&REPEAT_RATING_CLEARS);
                let rating = if toggle && self.catalog.photo(id).rating == rating {
                    0
                } else {
                    rating
                };
                self.mark_photos(&[id], "rating", None, cx, |photo| photo.rating = rating);
            }
            Decision::Label(index) => {
                let name = &self.catalog.label_names[index];
                let label = if self.catalog.photo(id).label.eq_ignore_ascii_case(name) {
                    String::new()
                } else {
                    name.clone()
                };
                self.mark_photos(&[id], "color label", None, cx, |photo| {
                    photo.label.clone_from(&label)
                });
            }
            Decision::Keeper => {
                let ids = session.order[session.group()].to_vec();
                self.mark_photos(&ids, "choose keeper", None, cx, |photo| {
                    photo.flag = if photo.id == id {
                        Flag::Picked
                    } else {
                        Flag::Rejected
                    };
                });
            }
        }
        if advance && let Some(next) = next {
            self.cull_select(next, cx);
        }
    }

    fn cull_counts(&self, session: &Session) -> Counts {
        let revision = self.catalog.revision();
        if let Some((cached_revision, counts)) = session.counts.get()
            && revision == cached_revision
        {
            return counts;
        }
        let mut counts = Counts::default();
        for &id in &session.order {
            if !self.catalog.contains(id) {
                continue;
            }
            match self.catalog.photo(id).flag {
                Flag::Picked => counts.kept += 1,
                Flag::Rejected => counts.rejected += 1,
                Flag::Unflagged => counts.undecided += 1,
            }
        }
        session.counts.set(Some((revision, counts)));
        counts
    }

    fn cull_pointer(&mut self, position: gpui_pre::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(session) = self
            .cull_mode
            .session
            .as_mut()
            .filter(|session| session.show_focus)
        else {
            return;
        };
        let point = session
            .pane
            .get()
            .and_then(|(bounds, aspect)| focus::pointer(bounds, position, aspect));
        if point != session.pointer {
            session.pointer = point;
            cx.notify();
        }
    }

    pub(crate) fn render_cull_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<gpui_pre::Div>> {
        let session = self.cull_mode.session.as_mut()?;
        if session.generation != self.generation
            || session.source != self.source
            || self.module != Module::Library
        {
            // The catalog can be replaced by an OS open event while the mode is active.
            session.summary = true;
            cx.defer_in(window, |app, window, cx| {
                app.finish_cull_mode(Finish::Done, window, cx)
            });
            return None;
        }
        if !self.catalog.contains(session.order[session.cursor])
            && let Some(index) = session
                .order
                .iter()
                .position(|&id| self.catalog.contains(id))
        {
            session.select(index);
        }
        let summary = session.summary;
        let counts = self.cull_counts(self.cull_mode.session.as_ref().unwrap());
        let root = div()
            .id("cull-mode")
            .debug_selector(|| "cull-mode".into())
            .track_focus(&self.focus)
            .key_context(if summary { "Laika" } else { "Laika LaikaCull" })
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(gpui_pre::rgb(0x111111))
            .text_color(gpui_pre::rgb(0xeeeeee))
            .font_family(ui::SANS)
            .text_size(px(13.0))
            .on_action(cx.listener(|app, _: &shortcuts::ExitGallery, window, cx| {
                app.cull_summary(window, cx)
            }))
            .on_action(cx.listener(|app, _: &shortcuts::Quit, _, cx| app.quit_app(cx)));
        let mut root = root;
        Command::Quit.listen_menu(root.interactivity(), cx);
        if summary {
            return Some(
                root.on_key_down(
                    cx.listener(|app, event: &gpui_pre::KeyDownEvent, window, cx| {
                        let key = &event.keystroke;
                        if key.modifiers.modified() {
                            return;
                        }
                        match key.key.as_str() {
                            "r" => app.finish_cull_mode(Finish::Rejects, window, cx),
                            "s" => app.finish_cull_mode(Finish::Stack, window, cx),
                            "enter" => app.finish_cull_mode(Finish::Done, window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }),
                )
                .child(self.render_cull_summary(counts, cx))
                .child(self.render_toasts(cx)),
            );
        }
        let root = root
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                app.cull_pointer(event.position, cx);
            }))
            .on_action(
                cx.listener(|app, _: &shortcuts::CullMode, window, cx| {
                    app.cull_summary(window, cx)
                }),
            )
            .on_action(cx.listener(|app, _: &shortcuts::NextPhoto, _, cx| app.cull_step(true, cx)))
            .on_action(
                cx.listener(|app, _: &shortcuts::PreviousPhoto, _, cx| app.cull_step(false, cx)),
            )
            .on_action(cx.listener(|app, _: &shortcuts::Undo, _, cx| app.undo(cx)))
            .on_action(cx.listener(|app, _: &shortcuts::Redo, _, cx| app.redo(cx)))
            .on_action(
                cx.listener(|app, _: &shortcuts::CullFocus, _, cx| app.toggle_cull_focus(cx)),
            );
        let mut root = root
            .child(self.render_cull_review(counts, window, cx))
            .child(self.render_toasts(cx));
        for command in [
            Command::CullMode,
            Command::CullFocus,
            Command::PreviousPhoto,
            Command::NextPhoto,
            Command::Undo,
            Command::Redo,
        ] {
            command.listen_menu(root.interactivity(), cx);
        }
        macro_rules! decisions {
            ($($action:ident => $decision:expr),+ $(,)?) => {$(
                root.interactivity().on_action(cx.listener(|app, _: &shortcuts::$action, window, cx| {
                    app.cull_decide($decision, window, cx)
                }));
                Command::$action.listen_menu(root.interactivity(), cx);
            )+};
        }
        decisions! {
            TogglePick => Decision::Flag(Flag::Picked),
            Unpick => Decision::Flag(Flag::Unflagged),
            Reject => Decision::Flag(Flag::Rejected),
            CullKeeper => Decision::Keeper,
            Rate0 => Decision::Rating(0),
            Rate1 => Decision::Rating(1),
            Rate2 => Decision::Rating(2),
            Rate3 => Decision::Rating(3),
            Rate4 => Decision::Rating(4),
            Rate5 => Decision::Rating(5),
            LabelRed => Decision::Label(0),
            LabelYellow => Decision::Label(1),
            LabelGreen => Decision::Label(2),
            LabelBlue => Decision::Label(3),
            LabelPurple => Decision::Label(4),
        }
        Some(root)
    }

    fn toggle_cull_focus(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.cull_mode.session.as_mut() {
            session.show_focus = !session.show_focus;
            session.pointer = None;
            if !session.show_focus {
                self.cull_mode.focus.clear(cx);
            }
            cx.notify();
        }
    }

    fn render_cull_review(
        &mut self,
        counts: Counts,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui_pre::Div {
        let session = self.cull_mode.session.as_ref().unwrap();
        let cursor = session.cursor;
        let id = session.order[cursor];
        let group = session.group();
        let width = window.viewport_size().width.as_f32();
        let panes = ((width / 225.0) as usize).clamp(2, 5);
        let page = centered(group.clone(), cursor, panes);
        let strip = centered(
            0..session.order.len(),
            cursor,
            (width / STRIP_PITCH).max(1.0) as usize,
        );
        let members: Vec<_> = page
            .clone()
            .zip(session.order[page].iter().copied())
            .collect();
        let cells: Vec<_> = strip
            .clone()
            .zip(session.order[strip].iter().copied())
            .collect();
        let focus_on = session.show_focus;
        let pointer = session.pointer;
        let pane_bounds = session.pane.clone();
        let source = self.source_title(&session.source);
        let progress = format!("{} / {}", cursor + 1, session.order.len());
        let key = |command: Command, name| {
            let key = command.label(cx);
            if key.is_empty() {
                String::from(name)
            } else {
                format!("{key} {name}")
            }
        };
        let keeper = key(Command::CullKeeper, "Choose keeper");
        let focus = key(
            Command::CullFocus,
            if focus_on {
                "Hide focus inset"
            } else {
                "100% focus"
            },
        );
        let decisions = [
            key(Command::TogglePick, "Keep"),
            key(Command::Reject, "Reject"),
            key(Command::Unpick, "Clear flag"),
        ]
        .join(" · ");
        let advance = self
            .prefs
            .value(&AUTO_ADVANCE)
            .enabled(window.capslock().on);
        let chosen = self.catalog.contains(id);
        // Prioritize the active frame before filling its neighbours or the strip.
        let active_image = if chosen {
            self.review_image(id, cx)
        } else {
            None
        };
        let focus_available = chosen && self.catalog.photo(id).exif.video.is_none();
        let inset = if focus_available && focus_on {
            Some(self.cull_focus_inset(id, pointer, window.scale_factor(), cx))
        } else {
            None
        };
        let mut frame_row = div().flex().flex_1().min_h(px(0.0)).gap(px(4.0));
        for (index, id) in members {
            if !self.catalog.contains(id) {
                continue;
            }
            let active = index == cursor;
            let image = if active {
                active_image.clone()
            } else {
                self.review_image(id, cx)
            };
            let aspect = image.as_ref().map(|(_, (w, h))| w / h.max(1.0));
            let failed = self.review_preview_failed(id);
            let photo = self.catalog.photo(id);
            let name = photo.name.clone();
            let marks = photo_marks(photo, self.catalog.label_index(&photo.label));
            let preview = div()
                .id(("cull-photo", id))
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_pre::black())
                .when(active && focus_on, |e| {
                    let bounds = pane_bounds.clone();
                    e.child(
                        canvas(
                            move |rect, _, _| bounds.set(aspect.map(|aspect| (rect, aspect))),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                })
                .children(
                    image.map(|(image, _)| img(image).size_full().object_fit(ObjectFit::Contain)),
                )
                .when(aspect.is_none(), |e| {
                    e.child(if failed {
                        "Preview unavailable"
                    } else {
                        "Loading preview…"
                    })
                });
            frame_row = frame_row.child(
                div()
                    .id(("cull-frame", id))
                    .debug_selector(move || format!("cull-frame-{id}"))
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if active {
                        gpui_pre::rgb(0xf6ca72)
                    } else {
                        gpui_pre::rgb(0x303030)
                    })
                    .child(preview)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(3.0))
                            .child(div().min_w(px(0.0)).truncate().child(name))
                            .child(marks),
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.cull_select(index, cx);
                        window.focus(&app.focus, cx);
                    })),
            );
        }
        let mut filmstrip = div()
            .flex()
            .flex_none()
            .justify_center()
            .gap(px(4.0))
            .py(px(4.0))
            .overflow_hidden();
        for (index, id) in cells {
            if !self.catalog.contains(id) {
                continue;
            }
            let image = self.thumb(id, cx);
            let photo = self.catalog.photo(id);
            let label = self.catalog.label_index(&photo.label);
            let rejected = photo.rejected();
            let picked = photo.picked();
            filmstrip = filmstrip.child(
                div()
                    .id(("cull-strip", id))
                    .relative()
                    .flex_none()
                    .w(px(STRIP_PITCH - 4.0))
                    .h(px(47.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if index == cursor {
                        gpui_pre::rgb(0xf6ca72)
                    } else {
                        gpui_pre::rgb(0x303030)
                    })
                    .bg(gpui_pre::black())
                    .children(
                        image.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .absolute()
                            .right(px(3.0))
                            .bottom(px(2.0))
                            .px(px(3.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(gpui_pre::rgb(0x171717))
                            .when(picked, |e| e.child("✓"))
                            .when(rejected, |e| e.child("×"))
                            .children(label.map(|label| label_dot(label, 7.0))),
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.cull_select(index, cx);
                        window.focus(&app.focus, cx);
                    })),
            );
        }
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(source))
                    .child(progress)
                    .child(counts.text())
                    .child(
                        Button::new("Finish")
                            .id(ui::id("cull-finish"))
                            .variant(Variant::Ghost)
                            .size(Size::Small)
                            .on_click(
                                cx.listener(|app, _, window, cx| app.cull_summary(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .child(frame_row)
                    .children(inset),
            )
            .child(filmstrip)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .pb(px(5.0))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(decisions))
                    .when(group.len() > 1, |e| {
                        e.child(format!("{} frames", group.len())).child(
                            Button::new(keeper)
                                .id(ui::id("cull-keeper"))
                                .variant(Variant::Ghost)
                                .size(Size::Small)
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.cull_decide(Decision::Keeper, window, cx)
                                })),
                        )
                    })
                    .child(div().child(if advance {
                        "Auto-advance on"
                    } else {
                        "Auto-advance off"
                    }))
                    .when(focus_available, |e| {
                        e.child(
                            Button::new(focus)
                                .id(ui::id("cull-focus"))
                                .variant(Variant::Ghost)
                                .size(Size::Small)
                                .on_click(cx.listener(|app, _, _, cx| app.toggle_cull_focus(cx))),
                        )
                    }),
            )
    }

    fn render_cull_summary(&self, counts: Counts, cx: &Context<Self>) -> impl IntoElement + use<> {
        let click = |finish| {
            cx.listener(move |app, _, window, cx| app.finish_cull_mode(finish, window, cx))
        };
        div()
            .id("cull-summary")
            .debug_selector(|| "cull-summary".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.0))
            .child(div().text_size(px(23.0)).child("Cull summary"))
            .child(counts.text())
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        Button::new("Show rejects (R)")
                            .id(ui::id("cull-show-rejects"))
                            .variant(Variant::Ghost)
                            .on_click(click(Finish::Rejects)),
                    )
                    .child(
                        Button::new("Stack the rest (S)")
                            .id(ui::id("cull-stack-rest"))
                            .variant(Variant::Ghost)
                            .on_click(click(Finish::Stack)),
                    )
                    .child(
                        Button::new("Done")
                            .id(ui::id("cull-done"))
                            .on_click(click(Finish::Done)),
                    ),
            )
    }
}

fn centered(range: Range<usize>, cursor: usize, capacity: usize) -> Range<usize> {
    let start = cursor.saturating_sub(capacity / 2).clamp(
        range.start,
        range.end.saturating_sub(capacity).max(range.start),
    );
    start..(start + capacity).min(range.end)
}

fn photo_marks(photo: &Photo, label: Option<usize>) -> gpui_pre::Div {
    let flag = match photo.flag {
        Flag::Picked => "Kept",
        Flag::Rejected => "Rejected",
        Flag::Unflagged => "Undecided",
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(7.0))
        .child(flag)
        .child(if photo.rating == 0 {
            "☆".into()
        } else {
            "★".repeat(photo.rating as usize)
        })
        .children(label.map(|label| label_dot(label, 9.0)))
        .when(!photo.label.is_empty(), |e| e.child(photo.label.clone()))
}

fn is_fullscreen(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    {
        window.is_simple_fullscreen()
    }
    #[cfg(target_os = "linux")]
    {
        window.is_fullscreen()
    }
}

fn toggle_fullscreen(window: &Window) {
    #[cfg(target_os = "macos")]
    window.toggle_simple_fullscreen();
    #[cfg(target_os = "linux")]
    window.toggle_fullscreen();
}

#[cfg(test)]
mod tests;
