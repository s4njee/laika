//! A bounded preview cache for the second display's sRGB surface.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui_pre::{Context, Priority, RenderImage};

use crate::{
    app::render_shown,
    catalog::{Origin, Photo, PhotoId, load_source},
    imaging::{Prepared, Settings, Show, develop_to, space::Target},
    thumbs::{THUMB_EDGE, load_thumb_source},
};

use super::View;

#[derive(Clone)]
pub(super) struct Input {
    pub id: PhotoId,
    origin: Origin,
    settings: Settings,
    white: (f32, f32),
    video: bool,
}

impl Input {
    pub fn new(photo: &Photo) -> Self {
        Self {
            id: photo.id,
            origin: photo.origin.clone(),
            settings: photo.settings,
            white: photo.white(),
            video: photo.exif.video.is_some(),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.origin == other.origin && self.settings == other.settings && self.white == other.white
    }

    fn render(&self, edge: u32) -> Result<Arc<RenderImage>, String> {
        let source = if self.video {
            crate::video::poster(self.origin.path().ok_or("The video is unavailable.")?, edge)?
        } else if edge == THUMB_EDGE {
            load_thumb_source(&self.origin)?
        } else {
            load_source(&self.origin, Some(edge))?
        };
        let white = source.as_shot.unwrap_or(self.white);
        let prepared = Prepared::new(Arc::new(source));
        Ok(render_shown(develop_to(
            &prepared,
            &self.settings,
            white,
            Show::Photo,
            &Target::SRGB,
        )))
    }
}

struct Frame {
    input: Input,
    image: Result<Arc<RenderImage>, String>,
    used: u64,
}

#[derive(Default)]
pub(super) struct Images {
    frames: HashMap<(PhotoId, u32), Frame>,
    pending: HashSet<(PhotoId, u32)>,
    clock: u64,
}

impl View {
    pub(super) fn image(
        &mut self,
        input: &Input,
        large: bool,
        thumbnail: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) -> Option<Result<Arc<RenderImage>, String>> {
        if large {
            if let Some(Ok(image)) = self.request_image(input, self.edge, cx) {
                return Some(Ok(image));
            }
        }
        if let Some(thumbnail) = thumbnail {
            return Some(Ok(thumbnail));
        }
        self.request_image(input, THUMB_EDGE, cx)
    }

    fn request_image(
        &mut self,
        input: &Input,
        edge: u32,
        cx: &mut Context<Self>,
    ) -> Option<Result<Arc<RenderImage>, String>> {
        let key = (input.id, edge);
        self.images.clock += 1;
        if let Some(frame) = self.images.frames.get_mut(&key)
            && frame.input.matches(input)
        {
            frame.used = self.images.clock;
            return Some(frame.image.clone());
        }
        if self.images.pending.len() >= 2 || !self.images.pending.insert(key) {
            return None;
        }
        let input = input.clone();
        let job = cx
            .background_executor()
            .spawn_with_priority(Priority::Low, async move {
                let image = input.render(edge);
                (input, image)
            });
        cx.spawn(async move |view, cx| {
            let (input, image) = job.await;
            view.update(cx, |view, cx| {
                let images = &mut view.images;
                images.pending.remove(&key);
                let frame = Frame {
                    input,
                    image,
                    used: images.clock,
                };
                let prior = images.frames.insert(key, frame);
                if let Some(Frame {
                    image: Ok(image), ..
                }) = prior
                {
                    cx.drop_image(image, None);
                }
                let limit = if edge == THUMB_EDGE { 192 } else { 12 };
                let same_size = images.frames.iter().filter(|&((_, size), _)| *size == edge);
                if same_size.clone().count() > limit
                    && let Some((&old, _)) = same_size.min_by_key(|(_, frame)| frame.used)
                    && let Some(Frame {
                        image: Ok(image), ..
                    }) = images.frames.remove(&old)
                {
                    cx.drop_image(image, None);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }
}
