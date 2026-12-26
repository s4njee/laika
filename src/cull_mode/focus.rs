//! The focus inset uses native source pixels, with a single coalescing background worker.

use std::sync::Arc;

use gpui_pre::{
    Bounds, Context, ObjectFit, Pixels, Point, Priority, RenderImage, div, img, prelude::*, px,
};

use crate::{
    app::{Laika, render_shown},
    catalog::{Origin, PhotoId, load_source},
    imaging::{
        Developed, Prepared, Settings, Show, develop_region_to, develop_to, region_apron,
        space::{self, Target},
        tiles,
    },
};

const EDGE: u32 = 224;
const STEPS: f32 = 128.0;

#[derive(Clone, PartialEq)]
struct Input {
    generation: u64,
    id: PhotoId,
    origin: Origin,
    settings: Settings,
    white: (f32, f32),
    target: Target,
}

#[derive(Clone, Copy, PartialEq)]
enum Centre {
    Crop(u16, u16),
    Camera(f32, f32),
}

#[derive(Clone, PartialEq)]
struct Request {
    input: Input,
    centre: Centre,
}

enum Guide {
    File { preview: Prepared, full: (u32, u32) },
    Sample(image::RgbaImage),
}

#[derive(Default)]
pub(super) struct Inset {
    running: bool,
    epoch: u64,
    guide: Option<(Input, Arc<Guide>)>,
    ready: Option<(Request, Result<Arc<RenderImage>, String>)>,
}

impl Inset {
    #[cfg(test)]
    pub(super) fn ready_size(&self) -> Option<(i32, i32)> {
        let image = self.ready.as_ref()?.1.as_ref().ok()?;
        let size = image.size(0);
        Some((size.width.0, size.height.0))
    }

    pub(super) fn clear(&mut self, cx: &mut Context<Laika>) {
        self.epoch = self.epoch.wrapping_add(1);
        self.guide = None;
        if let Some((_, Ok(image))) = self.ready.take() {
            cx.drop_image(image, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_pre::{point, size};

    #[test]
    fn pointer_tracks_the_letterboxed_photo_and_native_patch_stays_in_bounds() {
        let area = Bounds::new(point(px(10.0), px(20.0)), size(px(200.0), px(200.0)));
        assert_eq!(
            pointer(area, point(px(60.0), px(95.0)), 2.0),
            Some((32, 32))
        );
        assert_eq!(pointer(area, point(px(60.0), px(40.0)), 2.0), None);
        assert_eq!(patch((1000, 800), (500.0, 400.0)), (388, 288, 224, 224));
        assert_eq!(patch((1000, 100), (999.0, 5.0)), (776, 0, 224, 100));
    }
}

impl Laika {
    pub(super) fn cull_focus_inset(
        &mut self,
        id: PhotoId,
        pointer: Option<(u16, u16)>,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> gpui_pre::Div {
        let centre = if let Some((x, y)) = pointer {
            Centre::Crop(x, y)
        } else {
            let points = self.request_camera_points(id, cx);
            points
                .iter()
                .find(|point| point.subject)
                .or_else(|| points.first())
                .map_or(
                    Centre::Crop((STEPS / 2.0) as u16, (STEPS / 2.0) as u16),
                    |point| Centre::Camera(point.x, point.y),
                )
        };
        let photo = self.catalog.photo(id);
        let request = Request {
            input: Input {
                generation: self.generation,
                id,
                origin: photo.origin.clone(),
                settings: photo.settings,
                white: photo.white(),
                target: space::display(),
            },
            centre,
        };
        let result = self.request_cull_focus(request, cx);
        let caption = match (&result, centre) {
            (None, _) => "Loading focus inset…",
            (Some(Err(_)), _) => "Full-resolution focus unavailable",
            (Some(Ok(_)), Centre::Camera(..)) => "100% · Camera focus",
            (Some(Ok(_)), _) if pointer.is_some() => "100% · Pointer",
            (Some(Ok(_)), _) => "100% · Centre",
        };
        div()
            .absolute()
            .right(px(9.0))
            .bottom(px(28.0))
            .w(px(EDGE as f32 / scale + 2.0))
            .flex()
            .flex_col()
            .items_center()
            .bg(gpui_pre::rgb(0x171717))
            .border_1()
            .border_color(gpui_pre::rgb(0xe2e2e2))
            .children(result.and_then(Result::ok).map(|image| {
                let size = image.size(0);
                img(image)
                    .w(px(size.width.0 as f32 / scale))
                    .h(px(size.height.0 as f32 / scale))
                    .object_fit(ObjectFit::Fill)
            }))
            .child(
                div()
                    .px(px(4.0))
                    .py(px(3.0))
                    .text_size(px(11.0))
                    .child(caption),
            )
    }

    fn request_cull_focus(
        &mut self,
        request: Request,
        cx: &mut Context<Self>,
    ) -> Option<Result<Arc<RenderImage>, String>> {
        let inset = &mut self.cull_mode.focus;
        if let Some((done, result)) = &inset.ready
            && *done == request
        {
            return Some(result.clone());
        }
        let fallback = inset
            .ready
            .as_ref()
            .filter(|(done, _)| done.input == request.input)
            .map(|(_, result)| result.clone());
        if inset.running {
            return fallback;
        }
        inset.running = true;
        let epoch = inset.epoch;
        let guide = inset
            .guide
            .as_ref()
            .filter(|(input, _)| *input == request.input)
            .map(|(_, guide)| guide.clone());
        let job = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                let loaded = guide.map_or_else(|| Guide::load(&request.input).map(Arc::new), Ok);
                let rendered = match &loaded {
                    Ok(guide) => guide.render(&request),
                    Err(error) => Err(error.clone()),
                };
                (request, loaded.ok(), rendered)
            });
        cx.spawn(async move |this, cx| {
            let (request, guide, rendered) = job.await;
            let _ = this.update(cx, |app, cx| {
                let inset = &mut app.cull_mode.focus;
                inset.running = false;
                if inset.epoch == epoch {
                    inset.guide = guide.map(|guide| (request.input.clone(), guide));
                    if let Some((_, Ok(old))) = inset.ready.replace((request, rendered)) {
                        cx.drop_image(old, None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        fallback
    }
}

impl Guide {
    fn load(input: &Input) -> Result<Self, String> {
        if let Some(path) = input.origin.path() {
            let full = tiles::level_size(path, 0)?;
            let preview = Prepared::new(Arc::new(load_source(&input.origin, Some(1024))?));
            Ok(Self::File { preview, full })
        } else {
            let source = load_source(&input.origin, None)?;
            let white = source.as_shot.unwrap_or(input.white);
            let prepared = Prepared::new(Arc::new(source));
            let full = develop_to(
                &prepared,
                &input.settings,
                white,
                Show::Photo,
                &input.target,
            );
            Ok(Self::Sample(
                image::RgbaImage::from_raw(full.width, full.height, full.bgra)
                    .expect("developed buffer matches its size"),
            ))
        }
    }

    fn render(&self, request: &Request) -> Result<Arc<RenderImage>, String> {
        let (u, v) = match request.centre {
            Centre::Crop(x, y) => (f32::from(x) / STEPS, f32::from(y) / STEPS),
            Centre::Camera(x, y) => (x, y),
        };
        let input = &request.input;
        let developed = match self {
            Self::Sample(image) => {
                let (w, h) = image.dimensions();
                let rect = patch((w, h), (u * w as f32, v * h as f32));
                Developed {
                    width: rect.2,
                    height: rect.3,
                    bgra: image::imageops::crop_imm(image, rect.0, rect.1, rect.2, rect.3)
                        .to_image()
                        .into_raw(),
                    histogram: Default::default(),
                }
            }
            Self::File { preview, full } => {
                let settings = &input.settings;
                let (w, h) = (full.0 as f32, full.1 as f32);
                // Keep native samples for judging sharpness. Map the pointer through the
                // developed crop and warp before choosing the patch in the original.
                let point = match request.centre {
                    Centre::Camera(..) => (u * w, v * h),
                    Centre::Crop(..) => {
                        let warp = preview.warp_at(settings, w, h);
                        let crop = settings.crop;
                        let (cw, ch) = warp.size();
                        warp.to_photo_at(
                            (crop.left + u * crop.width()) * cw,
                            (crop.top + v * crop.height()) * ch,
                            crop.angle,
                        )
                    }
                };
                let (x, y, width, height) = patch(*full, point);
                let apron = region_apron(full.0);
                let origin = (
                    i64::from(x) - i64::from(apron),
                    i64::from(y) - i64::from(apron),
                );
                let path = input
                    .origin
                    .path()
                    .expect("native focus patch has an original");
                let mut region = tiles::render_region(
                    path,
                    0,
                    origin.0,
                    origin.1,
                    width + 2 * apron,
                    height + 2 * apron,
                )?
                .source;
                let edits = settings.retouches;
                if !edits.is_empty() {
                    tiles::retouch_region(&mut region, path, 0, origin, *full, preview, edits)?;
                }
                let corrected = preview.retouched(edits);
                let guide = corrected.as_deref().unwrap_or(preview);
                let white = preview.source.as_shot.unwrap_or(input.white);
                develop_region_to(
                    &region,
                    apron,
                    origin,
                    *full,
                    guide,
                    settings,
                    white,
                    Show::Photo,
                    &input.target,
                )
            }
        };
        Ok(render_shown(developed))
    }
}

fn patch((w, h): (u32, u32), (x, y): (f32, f32)) -> (u32, u32, u32, u32) {
    let patch_w = w.min(EDGE);
    let patch_h = h.min(EDGE);
    let x = (x.round() - patch_w as f32 / 2.0).clamp(0.0, (w - patch_w) as f32) as u32;
    let y = (y.round() - patch_h as f32 / 2.0).clamp(0.0, (h - patch_h) as f32) as u32;
    (x, y, patch_w, patch_h)
}

/// Convert a point within the letterboxed Fit preview to fractions of the developed crop.
pub(super) fn pointer(bounds: Bounds<Pixels>, p: Point<Pixels>, aspect: f32) -> Option<(u16, u16)> {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let fit_w = w.min(h * aspect);
    let fit_h = h.min(w / aspect);
    let left = bounds.origin.x.as_f32() + (w - fit_w) / 2.0;
    let top = bounds.origin.y.as_f32() + (h - fit_h) / 2.0;
    let (u, v) = ((p.x.as_f32() - left) / fit_w, (p.y.as_f32() - top) / fit_h);
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v))
        .then(|| ((u * STEPS).round() as u16, (v * STEPS).round() as u16))
}
