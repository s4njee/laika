//! Viewing aids shared by Library's Loupe and Compare and the Develop preview.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_pre::{
    Bounds, Context, Div, ImageId, Pixels, RenderImage, Window, div, fill, point, prelude::*, px,
    size,
};
use mkit::button::{Button, Size, Variant};
use mkit::context_menu::MenuItem;
use mkit::scrubbable_number_field::{ScrubbableNumberField, ValueCommitted};

use crate::app::{Laika, Module};
use crate::catalog::PhotoId;
use crate::imaging::{
    Show, camera_focus,
    geometry::{Crop, Warp},
    view_aids::{Overlay, Preview},
};
use crate::settings::{AID_PEAKING_COLOR, AID_PEAKING_THRESHOLD, AID_SCOPE, AID_ZEBRA_LEVEL};
use crate::ui::{self, palette, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    Histogram,
    Waveform,
    Parade,
}

impl Scope {
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("histogram", "Histogram"),
        ("waveform", "Waveform"),
        ("parade", "RGB Parade"),
    ];
    pub(crate) const IDS: &'static [&'static str] = &["histogram", "waveform", "parade"];
    const ALL: [Self; 3] = [Self::Histogram, Self::Waveform, Self::Parade];

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.id() == id)
    }

    pub(crate) fn id(self) -> &'static str {
        Self::OPTIONS[self as usize].0
    }

    fn label(self) -> &'static str {
        Self::OPTIONS[self as usize].1
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Guide {
    #[default]
    Off,
    Grid,
    Thirds,
    Aspect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RasterKey {
    photo_image: ImageId,
    options: Overlay,
}

#[derive(Default)]
struct Raster {
    running: bool,
    ready: Option<(RasterKey, Arc<RenderImage>)>,
}

struct CameraFocus {
    id: PhotoId,
    path: PathBuf,
    request: u64,
    /// Pending is `None`; a finished lookup can have zero points.
    points: Option<Vec<camera_focus::Point>>,
}

#[derive(Default)]
pub(crate) struct Aids {
    opened: bool,
    peaking: bool,
    zebras: bool,
    focus: bool,
    guide: Guide,
    aspect_fields: Option<[gpui_pre::Entity<ScrubbableNumberField>; 2]>,
    aspect: Option<[f32; 2]>,
    scope: Option<Scope>,
    raster: [Raster; 3],
    focus_cache: Vec<CameraFocus>,
    next_focus_request: u64,
    scope_image: Option<(ImageId, Scope, Arc<RenderImage>)>,
}

impl Aids {
    pub(crate) fn active(&self) -> bool {
        self.peaking || self.zebras || self.focus || self.guide != Guide::Off
    }

    pub(crate) fn clear_focus(&mut self, id: PhotoId) {
        self.focus_cache.retain(|record| record.id != id);
    }

    pub(crate) fn clear_catalog(&mut self) {
        self.focus_cache.clear();
    }
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Drawing {
    pub(crate) overlay: Option<Arc<RenderImage>>,
    pub(crate) points: Vec<camera_focus::Point>,
    guide: Guide,
    aspect: f32,
}

impl Drawing {
    pub(crate) fn has_marks(&self) -> bool {
        self.overlay.is_some() || self.guide != Guide::Off || !self.points.is_empty()
    }

    pub(crate) fn install(cell: &RefCell<Self>, drawing: Self) -> bool {
        let mut current = cell.borrow_mut();
        if *current == drawing {
            return false;
        }
        *current = drawing;
        true
    }

    pub(crate) fn paint(&self, bounds: Bounds<Pixels>, rect: Bounds<Pixels>, window: &mut Window) {
        if !self.has_marks() {
            return;
        }
        let clip = rect.intersect(&bounds);
        if clip.size.width <= Pixels::ZERO || clip.size.height <= Pixels::ZERO {
            return;
        }
        if let Some(image) = &self.overlay {
            let _ = window.paint_image(clip, rect, Default::default(), image.clone(), 0, false);
        }
        let fraction = |x, y| {
            point(
                rect.origin.x + rect.size.width * x,
                rect.origin.y + rect.size.height * y,
            )
        };
        let line = |window: &mut Window, a, b| {
            let ink = gpui_pre::white().opacity(0.8);
            let shadow = gpui_pre::black().opacity(0.7);
            let (a, b): (gpui_pre::Point<Pixels>, gpui_pre::Point<Pixels>) = (a, b);
            let wide = (b.x - a.x).max(px(1.0));
            let high = (b.y - a.y).max(px(1.0));
            let border = Bounds::new(
                point(a.x - px(1.0), a.y - px(1.0)),
                size(wide + px(2.0), high + px(2.0)),
            );
            window.paint_quad(fill(border.intersect(&clip), shadow));
            window.paint_quad(fill(Bounds::new(a, size(wide, high)).intersect(&clip), ink));
        };
        match self.guide {
            Guide::Grid | Guide::Thirds => {
                let count = if self.guide == Guide::Grid { 8 } else { 3 };
                for i in 1..count {
                    let f = i as f32 / count as f32;
                    line(window, fraction(f, 0.0), fraction(f, 1.0));
                    line(window, fraction(0.0, f), fraction(1.0, f));
                }
            }
            Guide::Aspect => {
                let (left, top, right, bottom) = aspect_rect(
                    rect.size.width.as_f32(),
                    rect.size.height.as_f32(),
                    self.aspect,
                );
                let a = fraction(left, top);
                let b = fraction(right, bottom);
                line(window, a, point(b.x, a.y));
                line(window, point(a.x, b.y), b);
                line(window, a, point(a.x, b.y));
                line(window, point(b.x, a.y), b);
            }
            Guide::Off => {}
        }
        for recorded in &self.points {
            let p = fraction(recorded.x, recorded.y);
            if !clip.contains(&p) {
                continue;
            }
            let ink = gpui_pre::rgb(if recorded.subject { 0xffd66a } else { 0x80e9ff });
            let edge = px(9.0);
            let full = px(18.0);
            let origin = point(p.x - edge, p.y - edge);
            for (start, dimensions) in [
                (origin, size(full, px(2.0))),
                (point(origin.x, p.y + edge), size(full, px(2.0))),
                (origin, size(px(2.0), full)),
                (point(p.x + edge, origin.y), size(px(2.0), full + px(2.0))),
            ] {
                let outline = Bounds::new(
                    point(start.x - px(1.0), start.y - px(1.0)),
                    size(dimensions.width + px(2.0), dimensions.height + px(2.0)),
                );
                window.paint_quad(fill(
                    outline.intersect(&clip),
                    gpui_pre::black().opacity(0.75),
                ));
                window.paint_quad(fill(Bounds::new(start, dimensions).intersect(&clip), ink));
            }
        }
    }
}

fn aspect_rect(width: f32, height: f32, aspect: f32) -> (f32, f32, f32, f32) {
    let w = (height * aspect / width).min(1.0);
    let h = (width / (aspect * height)).min(1.0);
    (
        (1.0 - w) * 0.5,
        (1.0 - h) * 0.5,
        (1.0 + w) * 0.5,
        (1.0 + h) * 0.5,
    )
}

fn preview<'a>(image: &'a RenderImage, clean: Option<&'a Vec<u8>>) -> Option<Preview<'a>> {
    let size = image.size(0);
    let (width, height) = (
        u32::try_from(size.width.0).ok()?,
        u32::try_from(size.height.0).ok()?,
    );
    let bgra = clean
        .filter(|bytes| bytes.len() == width as usize * height as usize * 4)
        .map(Vec::as_slice)
        .or_else(|| image.as_bytes(0))?;
    (width > 0 && height > 0).then_some(Preview {
        bgra,
        width,
        height,
    })
}

fn image(buffer: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Laika {
    pub(crate) fn scope_view(&self) -> Scope {
        self.aids
            .scope
            .unwrap_or_else(|| self.prefs.value(&AID_SCOPE))
    }

    pub(crate) fn render_scope_choice(&self, cx: &mut Context<Self>) -> Div {
        let arrow = ui::icon(
            crate::assets::Icon::ChevronDown,
            ui::layout::ICON_SMALL,
            palette(cx).text,
        );
        div().debug_selector(|| "scope-choice".into()).child(
            Button::new(self.scope_view().label())
                .id(ui::id("scope-choice"))
                .size(Size::Small)
                .variant(Variant::Ghost)
                .trailing(arrow)
                .on_click(
                    cx.listener(|app, event: &gpui_pre::ClickEvent, window, cx| {
                        app.open_menu(
                            crate::history::MenuTarget::DevelopScope,
                            event.position(),
                            window,
                            cx,
                        );
                    }),
                ),
        )
    }

    pub(crate) fn scope_items(&self) -> Vec<MenuItem> {
        Scope::ALL
            .into_iter()
            .map(|scope| {
                let item = MenuItem::new(scope.id(), scope.label());
                if self.scope_view() == scope {
                    item.checked(true).disabled(true)
                } else {
                    item
                }
            })
            .collect()
    }

    pub(crate) fn choose_scope(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(scope) = Scope::from_id(id) {
            self.aids.scope = Some(scope);
            cx.notify();
        }
    }

    pub(crate) fn render_scope(&mut self, cx: &mut Context<Self>) -> Div {
        let scope = self.scope_view();
        let current = self
            .loupe
            .image
            .borrow()
            .as_ref()
            .filter(|_| self.preview.photo == Some(self.selected))
            .cloned();
        let histogram = scope == Scope::Histogram;
        let cached = self.aids.scope_image.take();
        let old = if let Some(current) = current.filter(|_| !histogram) {
            match cached {
                Some((id, mode, image)) if id == current.id && mode == scope => {
                    self.aids.scope_image = Some((id, mode, image));
                    None
                }
                old => {
                    self.aids.scope_image =
                        preview(&current, self.preview.clean.as_deref()).map(|source| {
                            let chart =
                                crate::imaging::view_aids::scope(&source, scope == Scope::Parade);
                            (current.id, scope, image(chart))
                        });
                    old
                }
            }
        } else {
            cached
        };
        if let Some((_, _, old)) = old {
            cx.drop_image(old, None);
        }
        if histogram {
            return div().child(self.histogram_view.clone());
        }
        let p = palette(cx);
        let t = theme(cx);
        let chart = self
            .aids
            .scope_image
            .as_ref()
            .map(|(_, _, chart)| chart.clone());
        div()
            .w_full()
            .text_color(p.text_muted)
            .text_size(px(t.typography.caption))
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(px(t.spacing.xsmall))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .w(px(35.0))
                            .child("100%")
                            .child("50%")
                            .child("0%"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(90.0))
                            .bg(p.background)
                            .when_some(chart, |plot, chart| {
                                plot.child(
                                    gpui_pre::img(chart)
                                        .size_full()
                                        .object_fit(gpui_pre::ObjectFit::Fill),
                                )
                            }),
                    ),
            )
            .when(scope == Scope::Parade, |e| {
                e.child(div().ml(px(35.0 + t.spacing.xsmall)).flex().children(
                    [("Red", 0xf15b5e), ("Green", 0x5ddd85), ("Blue", 0x679eff)].map(
                        |(label, colour)| {
                            div()
                                .flex_1()
                                .text_center()
                                .text_color(gpui_pre::rgb(colour))
                                .child(label)
                        },
                    ),
                ))
            })
            .when(self.loupe.range.get().is_hdr(), |e| e.child("SDR signal"))
    }

    fn request_raster(
        &mut self,
        slot: usize,
        source: Arc<RenderImage>,
        clean: Option<Arc<Vec<u8>>>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let options = Overlay {
            peaking: self.aids.peaking.then(|| {
                (
                    crate::imaging::space::display()
                        .from_srgb_codes(self.prefs.value(&AID_PEAKING_COLOR).rgb()),
                    self.prefs.value(&AID_PEAKING_THRESHOLD),
                )
            }),
            zebras: self.aids.zebras.then(|| self.prefs.value(&AID_ZEBRA_LEVEL)),
        };
        let raster = &mut self.aids.raster[slot];
        if options == Overlay::default() {
            if let Some((_, old)) = raster.ready.take() {
                cx.drop_image(old, None);
            }
            return None;
        }
        let key = RasterKey {
            photo_image: source.id,
            options,
        };
        if let Some((_, ready)) = raster.ready.as_ref().filter(|(done, _)| *done == key) {
            return Some(ready.clone());
        }
        if raster.running {
            return None;
        }
        raster.running = true;
        let job = cx.background_executor().spawn(async move {
            preview(&source, clean.as_deref())
                .map(|p| image(crate::imaging::view_aids::overlay(&p, options)))
        });
        cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |app, cx| {
                let raster = &mut app.aids.raster[slot];
                raster.running = false;
                if let Some((_, old)) = raster.ready.take() {
                    cx.drop_image(old, None);
                }
                raster.ready = made.map(|made| (key, made));
                cx.notify();
            });
        })
        .detach();
        None
    }

    pub(crate) fn request_camera_points(
        &mut self,
        id: PhotoId,
        cx: &mut Context<Self>,
    ) -> Vec<camera_focus::Point> {
        let Some(path) = self
            .catalog
            .photo(id)
            .origin
            .path()
            .map(std::path::Path::to_owned)
        else {
            return Vec::new();
        };
        if let Some(record) = self
            .aids
            .focus_cache
            .iter()
            .find(|record| record.id == id && record.path == path)
        {
            return record.points.clone().unwrap_or_default();
        }
        // Rapid culling coalesces metadata work around the current frames.
        if self
            .aids
            .focus_cache
            .iter()
            .filter(|record| record.points.is_none())
            .count()
            >= 2
        {
            return Vec::new();
        }
        if self.aids.focus_cache.len() >= 48
            && let Some(at) = self
                .aids
                .focus_cache
                .iter()
                .position(|record| record.points.is_some())
        {
            self.aids.focus_cache.remove(at);
        }
        let request = self.aids.next_focus_request;
        self.aids.next_focus_request = request.wrapping_add(1);
        self.aids.focus_cache.push(CameraFocus {
            id,
            path: path.clone(),
            request,
            points: None,
        });
        let generation = self.generation;
        let job = cx.background_executor().spawn({
            let path = path.clone();
            async move { camera_focus::read(&path) }
        });
        cx.spawn(async move |this, cx| {
            let points = job.await;
            let _ = this.update(cx, move |app, cx| {
                if app.generation == generation
                    && let Some(record) = app
                        .aids
                        .focus_cache
                        .iter_mut()
                        .find(|record| record.request == request)
                {
                    record.points = Some(points);
                    cx.notify();
                }
            });
        })
        .detach();
        Vec::new()
    }

    pub(crate) fn aid_drawing(
        &mut self,
        slot: usize,
        id: PhotoId,
        photo: Arc<RenderImage>,
        clean: Option<Arc<Vec<u8>>>,
        geometry: Option<(&Warp, &Crop)>,
        cx: &mut Context<Self>,
    ) -> Drawing {
        let overlay = self.request_raster(slot, photo, clean, cx);
        let points = if let Some((warp, crop)) = geometry.filter(|_| self.aids.focus) {
            camera_focus::to_crop(&self.request_camera_points(id, cx), warp, crop)
        } else {
            Vec::new()
        };
        let [w, h] = self.aids.aspect.unwrap_or([16.0, 9.0]);
        Drawing {
            overlay,
            points,
            guide: self.aids.guide,
            aspect: w / h,
        }
    }

    pub(crate) fn sync_develop_aids(&mut self, cx: &mut Context<Self>) {
        let image = self.loupe.image.borrow().clone();
        let ordinary = self.module == Module::Develop
            && self.preview.photo == Some(self.selected)
            && self.show_mode() == Show::Photo
            && self.crop_tool.is_none()
            && !self.picker.on
            && self.target.is_none()
            && self.retouch.mode().is_none()
            && !self.masking.on
            && !self.lens_panel.guided;
        let drawing = if let Some(image) = image.filter(|_| ordinary && self.aids.active()) {
            let geometry = self
                .preview
                .prepared
                .as_ref()
                .zip(self.preview.shown_settings)
                .map(|(prepared, view)| (prepared.warp(&view), view.crop));
            self.aid_drawing(
                0,
                self.selected,
                image,
                self.preview.clean.clone(),
                geometry.as_ref().map(|(warp, crop)| (warp, crop)),
                cx,
            )
        } else {
            Drawing::default()
        };
        if Drawing::install(&self.loupe.aid_drawing, drawing) {
            self.viewport.update(cx, |_, cx| cx.notify());
        }
    }

    pub(crate) fn render_aid_bar(&mut self, cx: &mut Context<Self>) -> Div {
        let opened = self.aids.opened;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme(cx).spacing.xsmall))
            .child(control(
                "Viewing aids",
                "viewing-aids",
                opened || self.aids.active(),
                cx,
                |app, cx| {
                    app.aids.opened = !app.aids.opened;
                    cx.notify();
                },
            ));
        if !opened {
            return bar;
        }
        bar = bar
            .child(control(
                "Focus peaking",
                "aid-peaking",
                self.aids.peaking,
                cx,
                |app, cx| {
                    app.aids.peaking = !app.aids.peaking;
                    cx.notify();
                },
            ))
            .child(control(
                "Camera focus",
                "aid-camera-focus",
                self.aids.focus,
                cx,
                |app, cx| {
                    app.aids.focus = !app.aids.focus;
                    cx.notify();
                },
            ))
            .child(control(
                "Zebras",
                "aid-zebras",
                self.aids.zebras,
                cx,
                |app, cx| {
                    app.aids.zebras = !app.aids.zebras;
                    cx.notify();
                },
            ));
        if self.aids.focus {
            let status = self
                .aids
                .focus_cache
                .iter()
                .find(|record| record.id == self.selected)
                .and_then(|record| record.points.as_ref())
                .and_then(|points| {
                    if points.is_empty() {
                        Some("Camera focus unavailable")
                    } else if points[0].subject {
                        Some("EXIF subject location")
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    self.photo()
                        .origin
                        .path()
                        .is_none()
                        .then_some("Camera focus unavailable")
                });
            bar = bar.children(status.map(|status| {
                div()
                    .text_color(palette(cx).text_muted)
                    .text_size(px(theme(cx).typography.caption))
                    .child(status)
            }));
        }
        let guide = self.aids.guide;
        bar = bar.children(
            [
                ("Grid", "aid-grid", Guide::Grid),
                ("Thirds", "aid-thirds", Guide::Thirds),
                ("Aspect guide", "aid-aspect", Guide::Aspect),
            ]
            .map(|(label, id, mode)| {
                control(label, id, guide == mode, cx, move |app, cx| {
                    app.aids.guide = if app.aids.guide == mode {
                        Guide::Off
                    } else {
                        mode
                    };
                    cx.notify();
                })
            }),
        );
        if guide == Guide::Aspect {
            if self.aids.aspect_fields.is_none() {
                let values = self.aids.aspect.unwrap_or([16.0, 9.0]);
                let fields = [0, 1].map(|axis| {
                    let field = cx.new(|_| {
                        ScrubbableNumberField::new(f64::from(values[axis]))
                            .label(["Guide width", "Guide height"][axis])
                            .bounds(Some(1.0), Some(100.0))
                            .step(1.0)
                    });
                    cx.subscribe(&field, move |app, _, event: &ValueCommitted, cx| {
                        app.aids.aspect.get_or_insert([16.0, 9.0])[axis] =
                            event.value.clamp(1.0, 100.0) as f32;
                        cx.notify();
                    })
                    .detach();
                    field
                });
                self.aids.aspect_fields = Some(fields);
            }
            if let Some([width, height]) = &self.aids.aspect_fields {
                bar = bar
                    .child(div().w(px(52.0)).child(width.clone()))
                    .child("×")
                    .child(div().w(px(52.0)).child(height.clone()));
            }
        }
        bar
    }
}

fn control(
    label: &'static str,
    id: &'static str,
    active: bool,
    cx: &mut Context<Laika>,
    action: impl Fn(&mut Laika, &mut Context<Laika>) + 'static,
) -> Div {
    div().debug_selector(move || id.into()).child(
        Button::new(label)
            .id(ui::id(id))
            .size(Size::Small)
            .variant(if active {
                Variant::Secondary
            } else {
                Variant::Ghost
            })
            .on_click(cx.listener(move |app, _, _, cx| action(app, cx))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewing_aids_centred_aspect_guide_fits_landscape_and_portrait() {
        assert_eq!(aspect_rect(800.0, 400.0, 1.0), (0.25, 0.0, 0.75, 1.0));
        assert_eq!(aspect_rect(400.0, 800.0, 1.0), (0.0, 0.25, 1.0, 0.75));
        assert_eq!(aspect_rect(800.0, 400.0, 2.0), (0.0, 0.0, 1.0, 1.0));
    }
}
