//! System print dialogs for rendered pages.

use super::{Job, Spec};
use gpui_pre::Window;
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "windows")]
mod windows;

pub(super) enum Ready {
    #[cfg(target_os = "macos")]
    Mac(Vec<u8>, Spec),
    #[cfg(not(target_os = "macos"))]
    Completed(bool),
}

pub(super) fn parent(window: &Window) -> usize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return 0;
    };
    match handle.as_raw() {
        RawWindowHandle::Xlib(window) => window.window as usize,
        RawWindowHandle::Xcb(window) => window.window.get() as usize,
        RawWindowHandle::Win32(window) => window.hwnd.get() as usize,
        _ => 0,
    }
}

pub(super) fn prepare(job: &Job, parent: usize, cancel: &AtomicBool) -> Result<Ready, String> {
    #[cfg(target_os = "macos")]
    {
        let _ = parent;
        return Ok(Ready::Mac(
            super::files::pdf(job, false, cancel)?,
            job.spec.clone(),
        ));
    }
    #[cfg(target_os = "linux")]
    return linux_print(job, parent, cancel).map(Ready::Completed);
    #[cfg(target_os = "windows")]
    return windows::print(job, parent, cancel).map(Ready::Completed);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (job, parent, cancel);
        Err("Use Save PDF to print these pages on this platform.".into())
    }
}

impl Ready {
    pub(super) fn show(self) -> Result<bool, String> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Mac(pdf, spec) => mac_print(&pdf, &spec),
            #[cfg(not(target_os = "macos"))]
            Self::Completed(done) => Ok(done),
        }
    }
}

#[cfg(target_os = "macos")]
fn mac_print(bytes: &[u8], spec: &Spec) -> Result<bool, String> {
    use objc2::{
        MainThreadMarker, class, msg_send,
        rc::{Allocated, Retained},
        runtime::AnyObject,
    };
    use objc2_app_kit::{NSPaperOrientation, NSPrintInfo, NSPrintOperation};
    use objc2_foundation::{NSData, NSSize, NSString};

    #[link(name = "PDFKit", kind = "framework")]
    unsafe extern "C" {}

    let _main = MainThreadMarker::new().ok_or("The print dialog requires the main thread.")?;
    objc2::rc::autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        let (width, height) = spec.paper.points();
        // SAFETY: the operation retains its PDF document and print info until it finishes.
        unsafe {
            let document: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
            let document: Option<Retained<AnyObject>> = msg_send![document, initWithData: &*data];
            let document = document.ok_or("Couldn’t open the print document.")?;
            let shared = NSPrintInfo::sharedPrintInfo();
            let info: Retained<NSPrintInfo> = msg_send![&*shared, copy];
            info.setOrientation(NSPaperOrientation::Portrait);
            info.setPaperSize(NSSize::new(width, height));
            if spec.landscape {
                info.setOrientation(NSPaperOrientation::Landscape);
            }
            info.setLeftMargin(0.0);
            info.setRightMargin(0.0);
            info.setTopMargin(0.0);
            info.setBottomMargin(0.0);
            // PDFPrintPageScaleDownToFit is 2. Let the printer shrink for its imageable area.
            let operation: Option<Retained<NSPrintOperation>> = msg_send![
                &*document, printOperationForPrintInfo: &*info, scalingMode: 2isize, autoRotate: objc2::runtime::Bool::NO
            ];
            let operation = operation.ok_or("Couldn’t start the system print dialog.")?;
            operation.setJobTitle(Some(&NSString::from_str("Laika Print")));
            operation.setShowsPrintPanel(true);
            Ok(operation.runOperation())
        }
    })
}

#[cfg(target_os = "linux")]
fn linux_print(job: &Job, xid: usize, cancel: &AtomicBool) -> Result<bool, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::print::{
        Orientation, PageSetup, PreparePrintOptions, PrintOptions, PrintProxy,
    };
    use std::io::{Seek, Write};

    let bytes = super::files::pdf(job, false, cancel)?;
    let mut file = tempfile::tempfile().map_err(|error| error.to_string())?;
    file.write_all(&bytes)
        .and_then(|()| file.rewind())
        .map_err(|error| error.to_string())?;
    drop(bytes);
    let (width, height) = job.spec.paper.points();
    let orientation = if job.spec.landscape {
        Orientation::Landscape
    } else {
        Orientation::Portrait
    };
    let setup = PageSetup::default()
        .set_name(match job.spec.paper {
            super::Paper::Letter => "na_letter",
            super::Paper::Legal => "na_legal",
            super::Paper::A4 => "iso_a4",
            super::Paper::A3 => "iso_a3",
        })
        .set_width(width / super::POINTS_PER_MM)
        .set_height(height / super::POINTS_PER_MM)
        .set_orientation(orientation);
    let parent = (xid != 0).then(|| ashpd::WindowIdentifier::from_xid(xid as _));
    let outcome = pollster::block_on(async {
        let portal = PrintProxy::new().await?;
        let response = portal
            .prepare_print(
                parent.as_ref(),
                "Print from Laika",
                Default::default(),
                setup,
                PreparePrintOptions::default().set_modal(true),
            )
            .await?
            .response()?;
        if super::check_cancel(cancel).is_err() {
            return Ok(false);
        }
        portal
            .print(
                parent.as_ref(),
                "Laika Print",
                &file,
                PrintOptions::default().set_token(response.token),
            )
            .await?
            .response()?;
        Ok(true)
    });
    match outcome {
        Ok(printed) => Ok(printed),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(false),
        Err(error) => Err(format!("Couldn’t use the desktop print dialog. {error}")),
    }
}
