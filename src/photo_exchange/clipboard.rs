//! Platform clipboard image transport.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_pre::{App, ClipboardEntry, Image, Task};

use crate::export::FileType;
use crate::imaging::encode::Format;

pub(super) fn png_fallback(format: FileType) -> bool {
    cfg!(all(not(test), target_os = "macos"))
        || (cfg!(any(test, not(any(target_os = "linux", target_os = "macos"))))
            && matches!(format, FileType::Avif | FileType::Jxl | FileType::Heic))
}

pub(super) fn write(
    cx: &mut App,
    format: Format,
    bytes: Vec<u8>,
    fallback: Option<Vec<u8>>,
    cancel: Arc<AtomicBool>,
) -> Task<Result<(), String>> {
    #[cfg(all(target_os = "linux", not(test)))]
    {
        let wayland = cx.compositor_name() == "Wayland";
        let _ = fallback;
        cx.background_executor()
            .spawn(async move { linux::write(wayland, format, &bytes, &cancel) })
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let _ = (cx, cancel);
        Task::ready(macos::write(format, &bytes, fallback.as_deref()))
    }
    #[cfg(any(test, not(any(target_os = "linux", target_os = "macos"))))]
    {
        use gpui_pre::{ClipboardItem, ImageFormat};
        let _ = cancel;
        let (format, bytes) = match format {
            Format::Png => (ImageFormat::Png, bytes),
            Format::Jpeg => (ImageFormat::Jpeg, bytes),
            Format::Tiff => (ImageFormat::Tiff, bytes),
            Format::WebP => (ImageFormat::Webp, bytes),
            Format::Avif | Format::Jxl | Format::Heic => match fallback {
                Some(png) => (ImageFormat::Png, png),
                None => {
                    return Task::ready(Err("The clipboard requires a PNG representation.".into()));
                }
            },
        };
        let image = Image::from_bytes(format, bytes);
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(image)],
        });
        Task::ready(Ok(()))
    }
}

pub(super) fn read(cx: &App) -> Task<Result<Image, String>> {
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(image) = macos::read() {
        return Task::ready(Ok(image));
    }
    let read = cx.read_from_clipboard_async();
    cx.background_executor().spawn(async move {
        read.await
            .map_err(|error| error.to_string())?
            .and_then(|item| {
                item.entries.into_iter().find_map(|entry| match entry {
                    ClipboardEntry::Image(image) => Some(image),
                    _ => None,
                })
            })
            .ok_or_else(|| "The clipboard does not contain a supported image.".into())
    })
}

#[cfg(all(target_os = "linux", not(test)))]
mod linux {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::Format;

    pub(super) fn write(
        wayland: bool,
        format: Format,
        bytes: &[u8],
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let mime = match format {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Tiff => "image/tiff",
            Format::WebP => "image/webp",
            Format::Avif => "image/avif",
            Format::Jxl => "image/jxl",
            Format::Heic => "image/heic",
        };
        let (name, package, args) = if wayland {
            ("wl-copy", "wl-clipboard", &["--type", mime][..])
        } else {
            (
                "xclip",
                "xclip",
                &["-selection", "clipboard", "-in", "-t", mime][..],
            )
        };
        if cancel.load(Ordering::Relaxed) {
            return Err("Copy cancelled.".into());
        }
        let mut process = Command::new(name)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    format!("Install {package} to copy photos on this desktop.")
                } else {
                    format!("Couldn’t start {name}. {error}")
                }
            })?;
        let input = process
            .stdin
            .take()
            .expect("clipboard helper has piped stdin")
            .write_all(bytes);
        let status = process.wait().map_err(|error| error.to_string())?;
        if !status.success() {
            return Err(format!(
                "{name} could not publish the image to the clipboard."
            ));
        }
        input.map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use gpui_pre::{Image, ImageFormat};
    use objc2::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
    };
    use objc2_foundation::{NSArray, NSString};

    use super::Format;

    fn set_data(item: &AnyObject, identifier: &str, bytes: &[u8]) -> bool {
        let identifier = NSString::from_str(identifier);
        // NSData copies the Rust buffer. AppKit retains it as part of the pasteboard item.
        unsafe {
            let data: Retained<AnyObject> = msg_send![
                class!(NSData), dataWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len()
            ];
            let set: Bool = msg_send![item, setData: &*data, forType: &*identifier];
            set.as_bool()
        }
    }

    #[cfg(not(test))]
    pub(super) fn write(
        format: Format,
        bytes: &[u8],
        fallback: Option<&[u8]>,
    ) -> Result<(), String> {
        let board: Retained<AnyObject> =
            unsafe { msg_send![class!(NSPasteboard), generalPasteboard] };
        write_to(&board, format, bytes, fallback)
    }

    fn write_to(
        board: &AnyObject,
        format: Format,
        bytes: &[u8],
        fallback: Option<&[u8]>,
    ) -> Result<(), String> {
        let identifier = match format {
            Format::Png => "public.png",
            Format::Jpeg => "public.jpeg",
            Format::Tiff => "public.tiff",
            Format::WebP => "org.webmproject.webp",
            Format::Avif => "public.avif",
            Format::Jxl => "public.jpeg-xl",
            Format::Heic => "public.heic",
        };
        // The item advertises both representations of one photo to the receiving app.
        unsafe {
            let item: Retained<AnyObject> = msg_send![class!(NSPasteboardItem), new];
            if !set_data(&item, identifier, bytes)
                || fallback.is_some_and(|png| !set_data(&item, "public.png", png))
            {
                return Err("The photo could not be prepared for the pasteboard.".into());
            }
            let items = NSArray::from_slice(&[&*item]);
            let _: isize = msg_send![board, clearContents];
            let wrote: Bool = msg_send![board, writeObjects: &*items];
            if !wrote.as_bool() {
                return Err("The pasteboard could not be updated.".into());
            }
        }
        Ok(())
    }

    #[cfg(not(test))]
    pub(super) fn read() -> Option<Image> {
        let board: Retained<AnyObject> =
            unsafe { msg_send![class!(NSPasteboard), generalPasteboard] };
        read_from(&board)
    }

    fn get_data(board: &AnyObject, identifier: &str) -> Option<Vec<u8>> {
        let kind = NSString::from_str(identifier);
        unsafe {
            let data: Option<Retained<AnyObject>> = msg_send![board, dataForType: &*kind];
            let data = data?;
            let len: usize = msg_send![&*data, length];
            let bytes: *const c_void = msg_send![&*data, bytes];
            if !bytes.is_null() && len > 0 {
                return Some(std::slice::from_raw_parts(bytes.cast::<u8>(), len).to_vec());
            }
        }
        None
    }

    fn read_from(board: &AnyObject) -> Option<Image> {
        // Some apps put accompanying text on the pasteboard alongside the image.
        for (identifier, format) in [
            ("public.png", ImageFormat::Png),
            ("public.jpeg", ImageFormat::Jpeg),
            ("public.tiff", ImageFormat::Tiff),
            ("org.webmproject.webp", ImageFormat::Webp),
            ("com.compuserve.gif", ImageFormat::Gif),
            ("com.microsoft.bmp", ImageFormat::Bmp),
        ] {
            if let Some(bytes) = get_data(board, identifier) {
                return Some(Image::from_bytes(format, bytes));
            }
        }
        None
    }

    #[cfg(test)]
    #[test]
    fn mac_pasteboard_offers_the_preset_and_png_on_the_same_item() {
        objc2::rc::autoreleasepool(|_| unsafe {
            let board: Retained<AnyObject> =
                msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
            write_to(
                &board,
                Format::Tiff,
                b"preset representation",
                Some(b"png representation"),
            )
            .unwrap();
            assert_eq!(
                get_data(&board, "public.tiff").unwrap(),
                b"preset representation"
            );
            let pasted = read_from(&board).unwrap();
            assert_eq!(pasted.format, ImageFormat::Png);
            assert_eq!(pasted.bytes, b"png representation");
            let _: () = msg_send![&*board, releaseGlobally];
        });
    }
}
