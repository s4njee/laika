//! The format and quality controls attached to the macOS save panel.

use std::cell::Cell;
use std::path::Path;

use block2::RcBlock;
use futures::channel::oneshot;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSModalResponseAbort, NSModalResponseOK, NSPopUpButton, NSSavePanel, NSTextField, NSView,
};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};

use super::{Choice, FileType};

struct Controls {
    panel: Retained<NSSavePanel>,
    quality: Retained<NSTextField>,
    lossless: bool,
    formats: Vec<FileType>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "LaikaSaveCopyControls"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Controls]
    struct FormatControls;

    impl FormatControls {
        #[unsafe(method(formatChanged:))]
        fn format_changed(&self, popup: &NSPopUpButton) {
            let controls = self.ivars();
            let Some(&format) = controls.formats.get(popup.indexOfSelectedItem() as usize) else { return };
            let previous = controls.panel.nameFieldStringValue().to_string();
            let stem = previous.rsplit_once('.')
                .filter(|(_, extension)| controls.formats.iter().any(|kind| {
                    kind.extensions().iter().any(|ext| extension.eq_ignore_ascii_case(ext))
                }))
                .map_or(previous.as_str(), |(stem, _)| stem);
            allow_format(&controls.panel, format);
            controls.panel.setNameFieldStringValue(&NSString::from_str(&format!("{stem}.{}", format.extensions()[0])));
            controls.quality.setEnabled(format.has_quality(controls.lossless));
        }
    }
);

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn allow_format(panel: &NSSavePanel, format: FileType) {
    let extensions: Vec<_> = format
        .extensions()
        .iter()
        .map(|ext| NSString::from_str(ext))
        .collect();
    // This API also runs on macOS versions before UniformTypeIdentifiers.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&extensions)));
}

pub(super) async fn choose(
    folder: &Path,
    stem: &str,
    format: FileType,
    quality: u8,
    lossless: bool,
) -> Result<Option<Choice>, String> {
    let mtm = MainThreadMarker::new().ok_or("The save dialog requires the main thread.")?;
    let (sender, answer) = oneshot::channel();
    {
        let panel = NSSavePanel::savePanel(mtm);
        panel.setTitle(Some(&NSString::from_str("Save a Copy")));
        panel.setDirectoryURL(NSURL::from_directory_path(folder).as_deref());
        panel.setAllowsOtherFileTypes(false);
        panel.setExtensionHidden(false);
        panel.setShowsTagField(false);
        allow_format(&panel, format);
        panel.setNameFieldStringValue(&NSString::from_str(&format!(
            "{stem}.{}",
            format.extensions()[0]
        )));

        let accessory = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 350.0, 40.0));
        let format_label = NSTextField::labelWithString(&NSString::from_str("Format"), mtm);
        let quality_label = NSTextField::labelWithString(&NSString::from_str("Quality (%)"), mtm);
        format_label.setFrame(rect(12.0, 10.0, 54.0, 20.0));
        quality_label.setFrame(rect(222.0, 10.0, 75.0, 20.0));
        let popup = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(65.0, 8.0, 135.0, 25.0),
            false,
        );
        let quality_field =
            NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(298.0, 9.0, 42.0, 23.0));
        quality_field.setIntValue(i32::from(quality));
        quality_field.setEnabled(format.has_quality(lossless));
        let formats: Vec<_> = FileType::rendered_formats().collect();
        for kind in &formats {
            popup.addItemWithTitle(&NSString::from_str(kind.label()));
        }
        popup.selectItemAtIndex(
            formats
                .iter()
                .position(|kind| *kind == format)
                .unwrap_or_default() as isize,
        );
        accessory.addSubview(&format_label);
        accessory.addSubview(&popup);
        accessory.addSubview(&quality_label);
        accessory.addSubview(&quality_field);
        panel.setAccessoryView(Some(&accessory));

        let control = FormatControls::alloc(mtm).set_ivars(Controls {
            panel: panel.clone(),
            quality: quality_field,
            lossless,
            formats,
        });
        let control: Retained<FormatControls> = unsafe { msg_send![super(control), init] };
        // The completion handler keeps the popup's non-retaining action target alive.
        unsafe {
            popup.setTarget(Some(&control));
            popup.setAction(Some(sel!(formatChanged:)));
        }
        let sender = Cell::new(Some(sender));
        let completion = RcBlock::new(move |response: isize| {
            let Some(sender) = sender.take() else { return };
            let controls = control.ivars();
            let selected = if response == NSModalResponseOK {
                let selected_format = controls
                    .formats
                    .get(popup.indexOfSelectedItem() as usize)
                    .copied()
                    .unwrap_or(format);
                let value = controls.quality.stringValue().to_string();
                let selected_quality = value
                    .trim()
                    .parse::<i32>()
                    .map_or(quality, |value| value.clamp(0, 100) as u8);
                controls
                    .panel
                    .URL()
                    .and_then(|url| url.to_file_path())
                    .map(|path| {
                        Some(Choice {
                            path,
                            format: selected_format,
                            quality: selected_quality,
                        })
                    })
                    .ok_or_else(|| "The save dialog returned no local file.".into())
            } else if response == NSModalResponseAbort {
                Err("The save dialog could not be opened.".into())
            } else {
                Ok(None)
            };
            let _ = sender.send(selected);
        });
        panel.beginWithCompletionHandler(&completion);
    }
    answer.await.map_err(|error| error.to_string())?
}
