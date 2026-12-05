//! The display the window is on (L29).
//!
//! Left alone, macOS takes the window's pixels to be sRGB and converts them for the display.
//! That is right for sRGB's colours and can show nothing else: on a Display P3 screen a
//! photo's reds and greens stop where sRGB's do. So the window's layer is told that its
//! pixels are in the display's own colour space ([`follow_display`]), and every photo painted
//! is written for that space, which is read here and kept in [`space::display`]. Develop's
//! loupe, its tiles and Library's large previews are developed straight into it
//! ([`loupe_space`]), so a colour outside sRGB that the display can show is shown;
//! thumbnails and the smaller previews are developed for sRGB and converted when they are
//! turned into images (`app::render_image`).
//!
//! When the window moves to another display, or the display's profile is changed in System
//! Settings, the layer is told again and everything painted is made again. A display whose
//! profile is built on tables rather than primaries and tone curves is left to macOS, as
//! sRGB; `LAIKA_DISPLAY=srgb` does the same for any display.
//!
//! The interface's own colours are painted as they are, so on a wide-gamut display they are
//! the display's colours rather than sRGB's: greys are the same, accents a little stronger.

use std::time::Duration;

use web_time::Instant;

use gpui_pre::{Context, Window};

use crate::app::Laika;
use crate::catalog::PhotoId;
use crate::imaging::space::{self, Target};

/// What is known of the display the window is on.
#[derive(Default)]
pub struct Shown {
    /// Its Core Graphics id and its profile (hashed), when last looked at.
    seen: Option<(u32, u64)>,
    looked: Option<Instant>,
}

/// A display's profile is read again this often, in case it was changed in System Settings.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// The space Develop's loupe and its tiles are developed into: the display's, or while soft
/// proofing the display's by way of the proof.
pub fn loupe_space(proof: Option<&crate::soft_proof::Pass>) -> Target {
    proof.map_or_else(space::display, |pass| pass.space())
}

/// Tell the window's layer which colour space its pixels are in: `display`'s own, or with
/// `None` sRGB (which macOS then converts for the display). Returns whether it took.
#[cfg(target_os = "macos")]
fn follow_display(window: &Window, display: Option<u32>) -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayCopyColorSpace(display: u32) -> *const std::ffi::c_void;
    }

    // (GPUI's window has a `window_handle` of its own: this is the native one.)
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return false };
    let view = handle.ns_view.as_ptr() as *mut AnyObject;
    let space = match display {
        // SAFETY: an unknown display gives null; a colour space returned is ours to release.
        Some(id) => unsafe { std::ptr::NonNull::new(CGDisplayCopyColorSpace(id) as *mut CGColorSpace).map(|space| CFRetained::from_raw(space)) },
        // SAFETY: a framework constant.
        None => CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })),
    };
    let Some(space) = space else { return false };
    // SAFETY: the view is the window's own and alive while the window is borrowed; its layer
    // is GPUI's Metal layer, which is asked whether it takes a colour space before it is
    // given one.
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        if layer.is_null() {
            return false;
        }
        let takes: bool = msg_send![layer, respondsToSelector: sel!(setColorspace:)];
        if !takes {
            return false;
        }
        let _: () = msg_send![layer, setColorspace: &*space];
    }
    true
}

#[cfg(not(target_os = "macos"))]
fn follow_display(_: &Window, _: Option<u32>) -> bool {
    false
}

fn off() -> bool {
    std::env::var("LAIKA_DISPLAY").is_ok_and(|v| v.eq_ignore_ascii_case("srgb"))
}

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

impl Laika {
    /// Keep what is painted in the colour space of the display the window is on. Called every
    /// frame; it only looks when the display has changed or a while has passed.
    pub fn sync_display(&mut self, window: &Window, cx: &mut Context<Self>) {
        // (Tests paint nowhere, and stay in sRGB unless they say otherwise.)
        if cfg!(test) || off() {
            return;
        }
        let Some(id) = window.display(cx).map(|display| u64::from(display.id()) as u32) else { return };
        let now = Instant::now();
        let same = self.display.seen.is_some_and(|(seen, _)| seen == id);
        if same && self.display.looked.is_some_and(|at| now.duration_since(at) < LOOK_EVERY) {
            return;
        }
        self.display.looked = Some(now);
        let icc = space::display_icc(id);
        let key = icc.as_deref().map_or(0, hash);
        if self.display.seen == Some((id, key)) {
            return;
        }
        self.display.seen = Some((id, key));
        // The layer's pixels are the display's own from here on, or failing that sRGB's.
        let target = match icc.and_then(|icc| Target::from_icc(&icc)) {
            Some(target) if follow_display(window, Some(id)) => target,
            _ => {
                follow_display(window, None);
                Target::SRGB
            }
        };
        self.use_display(target, cx);
    }

    /// Paint for `target` from now on: every image made for the old display is made again.
    pub fn use_display(&mut self, target: Target, cx: &mut Context<Self>) {
        if !space::set_display(target) {
            return;
        }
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
        self.preview.before_ready = false;
        if self.has_photos() {
            self.request_develop(cx);
        }
        cx.notify();
    }
}
