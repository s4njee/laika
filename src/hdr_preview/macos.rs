//! Core Animation composites the extended-linear image on the same window as the SDR UI.

use std::sync::{Arc, Weak};

use core_foundation::{base::TCFType, string::CFString};
use core_graphics::{color_space::CGColorSpace, data_provider::CGDataProvider, image::CGImage};
use foreign_types::ForeignType;
use gpui_pre::{Bounds, Context, Pixels, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::app::Laika;
use crate::imaging::{develop::Developed16, hdr};

#[derive(Default)]
pub(crate) struct Layer {
    layer: Option<Retained<AnyObject>>,
    image: Weak<Developed16>,
}

impl Layer {
    pub(crate) fn supported() -> bool {
        // SAFETY: this asks Core Animation about an optional OS API.
        unsafe {
            msg_send![class!(CALayer), instancesRespondToSelector: sel!(setWantsExtendedDynamicRangeContent:)]
        }
    }

    pub(crate) fn paint(
        &mut self,
        clip: Bounds<Pixels>,
        rect: Bounds<Pixels>,
        image: &Arc<Developed16>,
        window: &Window,
    ) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        let visible = rect.intersect(&clip);
        if visible.size.width <= Pixels::ZERO || visible.size.height <= Pixels::ZERO {
            self.hide();
            return;
        }
        // SAFETY: GPUI supplies a view owned by the live AppKit window. Layer messages are
        // confined to the foreground, and availability of the EDR selectors is checked.
        unsafe {
            let parent: *mut AnyObject = msg_send![view, layer];
            if parent.is_null() {
                self.hide();
                return;
            }
            if self.layer.is_none() {
                let layer: Retained<AnyObject> = msg_send![class!(CALayer), new];
                if !Self::supported() {
                    return;
                }
                let _: () = msg_send![&*layer, setWantsExtendedDynamicRangeContent: true];
                let preferred_range: bool =
                    msg_send![&*layer, respondsToSelector: sel!(setPreferredDynamicRange:)];
                if preferred_range {
                    // The raw NSString value of CADynamicRangeHigh. The selector is optional
                    // so the same binary can still use the macOS 14 EDR API.
                    let high = objc2_foundation::NSString::from_str("high");
                    let _: () = msg_send![&*layer, setPreferredDynamicRange: &*high];
                }
                let _: () = msg_send![parent, addSublayer: &*layer];
                self.layer = Some(layer);
            }
            let layer = self.layer.as_deref().expect("the EDR layer was installed");
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            if !std::ptr::eq(self.image.as_ptr(), Arc::as_ptr(image)) {
                let Some(bitmap) = bitmap(image) else {
                    let _: () = msg_send![layer, setHidden: true];
                    let _: () = msg_send![class!(CATransaction), commit];
                    return;
                };
                let _: () = msg_send![layer, setContents: bitmap.as_ptr().cast::<AnyObject>()];
                let has_contents_headroom: bool =
                    msg_send![layer, respondsToSelector: sel!(setContentsHeadroom:)];
                if has_contents_headroom {
                    let peak = image
                        .rgb
                        .iter()
                        .copied()
                        .max()
                        .map_or(1.0, hdr::unpack)
                        .max(1.0);
                    let _: () = msg_send![layer, setContentsHeadroom: f64::from(peak)];
                }
                self.image = Arc::downgrade(image);
            }
            let parent_bounds: CGRect = msg_send![parent, bounds];
            let flipped: bool = msg_send![parent, isGeometryFlipped];
            let y = if flipped {
                f64::from(visible.origin.y.as_f32())
            } else {
                parent_bounds.size.height
                    - f64::from((visible.origin.y + visible.size.height).as_f32())
            };
            let frame = CGRect::new(
                CGPoint::new(f64::from(visible.origin.x.as_f32()), y),
                CGSize::new(
                    f64::from(visible.size.width.as_f32()),
                    f64::from(visible.size.height.as_f32()),
                ),
            );
            let unit = |length: Pixels, total: Pixels| f64::from(length.as_f32() / total.as_f32());
            let content = CGRect::new(
                CGPoint::new(
                    unit(visible.origin.x - rect.origin.x, rect.size.width),
                    unit(visible.origin.y - rect.origin.y, rect.size.height),
                ),
                CGSize::new(
                    unit(visible.size.width, rect.size.width),
                    unit(visible.size.height, rect.size.height),
                ),
            );
            let _: () = msg_send![layer, setFrame: frame];
            let _: () = msg_send![layer, setContentsRect: content];
            let _: () = msg_send![layer, setHidden: false];
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }

    pub(crate) fn hide(&mut self) {
        if let Some(layer) = self.layer.take() {
            // SAFETY: the retained layer was installed on this window's foreground thread.
            unsafe {
                let _: () = msg_send![&*layer, removeFromSuperlayer];
            }
        }
        self.image = Weak::new();
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.hide();
    }
}

fn bitmap(image: &Developed16) -> Option<CGImage> {
    use core_graphics::base::{kCGBitmapByteOrder32Host, kCGImageAlphaPremultipliedLast};

    let space = CGColorSpace::create_with_name(
        CFString::new("kCGColorSpaceExtendedLinearSRGB").as_concrete_TypeRef(),
    )?;
    let floats: Vec<f32> = image
        .rgb
        .chunks_exact(3)
        .flat_map(|rgb| {
            [
                hdr::unpack(rgb[0]),
                hdr::unpack(rgb[1]),
                hdr::unpack(rgb[2]),
                1.0,
            ]
        })
        .collect();
    struct FloatBytes(Vec<f32>);
    impl AsRef<[u8]> for FloatBytes {
        fn as_ref(&self) -> &[u8] {
            bytemuck::cast_slice(&self.0)
        }
    }
    let provider = CGDataProvider::from_buffer(Arc::new(FloatBytes(floats)));
    let bitmap_info = kCGBitmapByteOrder32Host | kCGImageAlphaPremultipliedLast | (1 << 8);
    Some(CGImage::new(
        image.width as usize,
        image.height as usize,
        32,
        128,
        image.width as usize * 16,
        &space,
        bitmap_info,
        &provider,
        true,
        0,
    ))
}

impl Laika {
    pub(crate) fn sync_edr(&mut self, window: &Window, cx: &mut Context<Self>, overlay: bool) {
        // The native layer is above the canvas. Let the ordinary canvas handle tools, split
        // views and app overlays so none are covered by it.
        let enabled = !cfg!(test)
            && self.has_photos()
            && self.hdr_preview_mode().is_hdr()
            && self.loupe.range.get().is_hdr()
            && self.preview.photo == Some(self.selected)
            && self.hdr_display_enabled(cx)
            && window.is_window_active()
            && !window.has_active_prompt()
            && !overlay
            && !self.before
            && !self.reference.on
            && !self.clip_overlay.any()
            && !self.loupe.aid_drawing.borrow().has_marks()
            && self.crop_tool.is_none()
            && !self.picker.on
            && !self.masking.on
            && self.target.is_none()
            && !self.lens_panel.guided
            && self.retouch.mode().is_none()
            && self.export_dialog.is_none()
            && self.import_dialog.is_none()
            && self.sync_dialog.is_none()
            && self.history_dialog.is_none()
            && self.catalog_dialog.is_none()
            && self.reject_dialog.is_none()
            && self.preset_dialog.is_none()
            && self.smart_editor.is_none()
            && self.help_dialog.is_none()
            && self.context_menu.is_none()
            && !self.command_tools.palette_open();
        if self.loupe.edr_allowed.replace(enabled) != enabled {
            if !enabled {
                self.loupe.edr.borrow_mut().hide();
            }
            self.viewport.update(cx, |_, cx| cx.notify());
        }
    }
}
