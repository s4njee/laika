//! Keep the preview and its output surface in the same colour space.

use gpui_pre::Context;

use crate::app::Laika;
use crate::catalog::PhotoId;
use crate::imaging::space::{self, Target};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod desktop;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use desktop::{Monitor, MonitorStatus, Shown};

#[cfg(target_os = "linux")]
pub(crate) use desktop::{secondary_x11_bounds, x11_window_outputs};
#[cfg(target_os = "macos")]
pub(crate) use desktop::tag_surface;

#[cfg(not(target_family = "wasm"))]
pub(crate) mod photo_window;

#[cfg(not(target_family = "wasm"))]
pub(crate) fn render_photo_frame(
    item: &crate::export::Item,
    edge: u32,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<std::sync::Arc<gpui_pre::RenderImage>, String> {
    use crate::{export::{self, ExportSettings}, imaging::output::Resize};
    use gpui_pre::RenderImage;
    use std::sync::Arc;

    let settings = ExportSettings {
        resize: Some(Resize::LongEdge(edge)),
        ..Default::default()
    };
    let photo = export::render_preview(item, &settings, cancel, edge)?;
    let (width, height) = photo.dimensions();
    let bgra: Vec<u8> = photo
        .pixels()
        .flat_map(|pixel| {
            let [r, g, b] = pixel.0.map(|value| ((u32::from(value) + 128) / 257) as u8);
            [b, g, r, 255]
        })
        .collect();
    let photo =
        image::RgbaImage::from_raw(width, height, bgra).ok_or("Couldn’t create the photo preview.")?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(photo)])))
}

/// The space Develop's loupe and its tiles are developed into, including any soft proof.
pub fn loupe_space(proof: Option<&crate::soft_proof::Pass>) -> Target {
    proof.map_or_else(space::display, |pass| pass.space())
}

impl Laika {
    /// Paint for `target` from now on: every image made for the old display is made again.
    pub fn use_display(&mut self, target: Target, cx: &mut Context<Self>) {
        let name = target.name().to_owned();
        if !space::set_display(target) {
            return;
        }
        log::info!("Display color space: {name}");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.clear_video_scrub(cx);
        let thumbs: Vec<PhotoId> = self.thumbs.keys().copied().collect();
        for id in thumbs {
            self.forget_thumb(id, cx);
        }
        self.review.forget_all(cx);
        self.forget_profile_thumbs(cx);
        self.clear_hover_preview(cx);
        self.forget_detail_pane(cx);
        // The proof's table ends in the display's space; the loupe and its tiles see that
        // their space has changed for themselves.
        self.forget_proof_table();
        self.preview.before_key = None;
        self.preview.clean = None;
        for image in [self.loupe.image.borrow_mut().take(), self.loupe.before.borrow_mut().take()].into_iter().flatten() {
            cx.drop_image(image, None);
        }
        if self.has_photos() {
            self.request_develop(cx);
        }
        cx.notify();
    }
}
