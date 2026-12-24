//! Grid clip previews use one decoder at a time, even when the pointer crosses many tiles.

use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui_pre::{AnyElement, Bounds, Context, Pixels, RenderImage, canvas, div, prelude::*, px};

use crate::{
    app::{Laika, LibraryView, Module, render_image},
    catalog::PhotoId,
};

use super::{Edit, Info, display_pixels, display_source};

const STEPS: u64 = 16;
const EDGE: u32 = 240;
const DELAY: Duration = Duration::from_millis(65);

#[derive(Clone, PartialEq)]
struct Request {
    generation: u64,
    tile: PhotoId,
    clip: PhotoId,
    path: PathBuf,
    info: Info,
    edit: Edit,
    slot: u64,
}

impl Request {
    fn position(&self) -> u64 {
        let range = self.edit.range(self.info);
        range.start + (range.end - range.start - 1).saturating_mul(self.slot) / STEPS
    }
}

#[derive(Default)]
pub(crate) struct Scrub {
    wanted: Option<Request>,
    decoding: bool,
    frame: Option<(PhotoId, u64, Arc<RenderImage>)>,
}

impl Laika {
    pub(crate) fn scrub_clip_for(&self, id: PhotoId) -> Option<PhotoId> {
        if self.catalog.photo(id).exif.video.is_some() {
            return Some(id);
        }
        let stack = self.catalog.stacks.containing(id)?;
        if stack.expanded || stack.members.first() != Some(&id) {
            return None;
        }
        let mut clips = stack.members.iter().copied().filter(|&member| {
            self.catalog.contains(member) && self.catalog.photo(member).exif.video.is_some()
        });
        let clip = clips.next()?;
        clips.next().is_none().then_some(clip)
    }

    pub(crate) fn grid_scrub_image(&self, id: PhotoId) -> Option<(u64, Arc<RenderImage>)> {
        self.video_scrub
            .frame
            .as_ref()
            .filter(|(tile, _, _)| *tile == id)
            .map(|(_, ms, image)| (*ms, image.clone()))
    }

    pub(crate) fn clear_video_scrub(&mut self, cx: &mut Context<Self>) {
        self.video_scrub.wanted = None;
        if let Some((_, _, image)) = self.video_scrub.frame.take() {
            cx.drop_image(image, None);
            cx.notify();
        }
    }

    fn scrub_grid_video_to(
        &mut self,
        tile: PhotoId,
        clip: PhotoId,
        fraction: f32,
        cx: &mut Context<Self>,
    ) {
        if self.module != Module::Library
            || self.library_view != LibraryView::Grid
            || !self.catalog.contains(clip)
        {
            return;
        }
        let photo = self.catalog.photo(clip);
        let (Some(path), Some(info)) = (photo.origin.path(), photo.exif.video) else {
            return;
        };
        let request = Request {
            generation: self.generation,
            tile,
            clip,
            path: path.to_owned(),
            info,
            edit: photo.clip_edit,
            slot: (fraction.clamp(0.0, 1.0) * STEPS as f32).round() as u64,
        };
        if self.video_scrub.wanted.as_ref() == Some(&request) {
            return;
        }
        if self
            .video_scrub
            .wanted
            .as_ref()
            .is_some_and(|old| old.tile != tile || old.edit != request.edit)
        {
            self.clear_video_scrub(cx);
        }
        self.video_scrub.wanted = Some(request);
        self.decode_video_scrub(cx);
    }

    fn decode_video_scrub(&mut self, cx: &mut Context<Self>) {
        if self.video_scrub.decoding || self.video_scrub.wanted.is_none() {
            return;
        }
        self.video_scrub.decoding = true;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(DELAY).await;
            let Ok(Some(request)) = app.update(cx, |app, _| {
                let request = app.video_scrub.wanted.clone();
                if request.is_none() {
                    app.video_scrub.decoding = false;
                }
                request
            }) else {
                return;
            };
            let work = request.clone();
            let target = crate::imaging::space::display();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (position, pixels) = display_source(
                        &work.path,
                        work.position(),
                        work.info,
                        work.edit.grade,
                        EDGE,
                    )?;
                    Ok::<_, String>((position, display_pixels(&pixels, &target)))
                })
                .await;
            let _ = app.update(cx, |app, cx| {
                app.video_scrub.decoding = false;
                if app.video_scrub.wanted.as_ref() != Some(&request) {
                    app.decode_video_scrub(cx);
                    return;
                }
                if app.generation == request.generation
                    && app.module == Module::Library
                    && app.library_view == LibraryView::Grid
                    && app.catalog.contains(request.clip)
                    && app.catalog.photo(request.clip).clip_edit == request.edit
                    && let Ok((position, pixels)) = result
                {
                    if let Some((_, _, old)) = app.video_scrub.frame.replace((
                        request.tile,
                        position,
                        render_image(pixels),
                    )) {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(crate) fn target(tile: PhotoId, clip: PhotoId, cx: &mut Context<Laika>) -> AnyElement {
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let track = bounds.clone();
    div()
        .id(("clip-scrub-target", tile))
        .absolute()
        .inset_0()
        .child(
            canvas(move |bounds, _, _| track.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_mouse_move(
            cx.listener(move |app, event: &gpui_pre::MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none()
                    && let Some(bounds) = bounds.get()
                    && bounds.size.width > px(0.0)
                {
                    let fraction =
                        f32::from(event.position.x - bounds.left()) / f32::from(bounds.size.width);
                    app.scrub_grid_video_to(tile, clip, fraction, cx);
                }
            }),
        )
        .on_hover(cx.listener(move |app, hovered: &bool, _, cx| {
            if !hovered
                && app
                    .video_scrub
                    .wanted
                    .as_ref()
                    .is_some_and(|request| request.tile == tile)
            {
                app.clear_video_scrub(cx);
            }
        }))
        .into_any_element()
}
