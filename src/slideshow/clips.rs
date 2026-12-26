//! Decode the active clip with the same trim, colour and audio as Library Loupe.

use std::sync::Arc;

use gpui_pre::{Context, RenderImage, Task};

use crate::{
    app::render_image,
    export::Item,
    imaging::{Developed, space},
    video::{self, Playback},
};

use super::Player;

#[derive(Default)]
pub(super) struct State {
    pub(super) task: Option<Task<()>>,
    pub(super) failed: bool,
    position: Option<u64>,
}

pub(super) fn poster(item: &Item, edge: u32) -> Result<Arc<RenderImage>, String> {
    let (info, edit) = item.clip.ok_or("The clip has no video stream.")?;
    let path = item
        .original_path()
        .ok_or("The clip original is unavailable.")?;
    let (_, source) = video::display_source(
        path,
        edit.poster_time(info),
        info,
        edit.grade,
        edge.min(video::PLAY_EDGE),
    )?;
    Ok(render_image(video::display_pixels(
        &source,
        &space::display(),
    )))
}

impl Player {
    pub(super) fn play_clip(&mut self, cx: &mut Context<Self>) {
        if self.clip.task.is_some() {
            return;
        }
        let index = self.wanted;
        let item = &self.photos[index];
        let (Some((info, edit)), Some(path)) = (item.clip, item.original_path()) else {
            self.clip_error("The clip original is unavailable.".into(), cx);
            return;
        };
        let path = path.to_owned();
        let range = edit.range(info);
        let start = self
            .clip
            .position
            .filter(|&position| range.contains(&position))
            .unwrap_or(range.start);
        let end = range.end;
        let original = path.clone();
        let job = cx
            .background_executor()
            .spawn(async move { Playback::start(&original, info, start, end, edit.grade) });
        self.clip.task = Some(cx.spawn(async move |player, cx| {
            let mut playback = match job.await {
                Ok(playback) => playback,
                Err(error) => {
                    let _ = player.update(cx, |player, cx| player.clip_error(error, cx));
                    return;
                }
            };
            let mut displayed = false;
            loop {
                cx.background_executor().timer(video::POLL).await;
                let (frame, ended) = {
                    let mut stream = playback
                        .stream
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    (stream.frame.take(), stream.ended)
                };
                if let Some(mut frame) = frame {
                    if !displayed && info.audio {
                        playback.start_audio(&path, frame.ms, end);
                    }
                    displayed = true;
                    space::display().convert_bgra(&mut frame.bgra, frame.width as usize);
                    let image = render_image(Developed {
                        width: frame.width,
                        height: frame.height,
                        bgra: frame.bgra,
                        histogram: Default::default(),
                    });
                    let displayed = player
                        .update(cx, |player, cx| {
                            if player.wanted != index || !player.playing {
                                return false;
                            }
                            player.clip.position = Some(frame.ms);
                            if let Some(slide) =
                                player.current.as_mut().filter(|slide| slide.index == index)
                                && let Ok(old) = std::mem::replace(&mut slide.pixels, Ok(image))
                            {
                                cx.drop_image(old, None);
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !displayed {
                        return;
                    }
                }
                if ended {
                    let _ = player.update(cx, |player, cx| {
                        if player.wanted == index && player.playing {
                            if displayed {
                                player.advance(cx);
                            } else {
                                player.clip_error("FFmpeg couldn’t play this clip.".into(), cx);
                            }
                        }
                    });
                    return;
                }
            }
        }));
    }

    fn clip_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.clip.task = None;
        self.clip.failed = true;
        if let Some(slide) = &mut self.current
            && let Ok(image) = std::mem::replace(&mut slide.pixels, Err(error))
        {
            cx.drop_image(image, None);
        }
        if self.options.repeat && self.photos.len() == 1 {
            self.playing = false;
            self.ended = true;
        } else {
            self.arm(cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn clip_position(&self) -> Option<u64> {
        self.clip.position
    }
}
