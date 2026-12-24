//! Image Capture browsing and camera sessions are owned by the app's main thread.

use std::cell::{Cell, RefCell};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use block2::RcBlock;
use futures::{
    channel::oneshot,
    future::{self, Either},
};
use gpui_pre::AsyncApp;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL,
};
use objc2_image_capture_core::*;

use super::{
    Device,
    staging::{self, Downloaded, File, Transfers},
};
use crate::ingest::{Progress, ScanOptions};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct BrowserDelegate;

    unsafe impl NSObjectProtocol for BrowserDelegate {}
    unsafe impl ICDeviceBrowserDelegate for BrowserDelegate {
        #[unsafe(method(deviceBrowser:didAddDevice:moreComing:))]
        fn added(&self, _: &ICDeviceBrowser, _: &ICDevice, _: bool) {}
        #[unsafe(method(deviceBrowser:didRemoveDevice:moreGoing:))]
        fn removed(&self, _: &ICDeviceBrowser, _: &ICDevice, _: bool) {}
    }
);

struct Browser {
    native: Retained<ICDeviceBrowser>,
    _delegate: Retained<BrowserDelegate>,
}

thread_local! {
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
}

fn cameras() -> Vec<Retained<ICCameraDevice>> {
    let Some(main) = MainThreadMarker::new() else {
        return Vec::new();
    };
    BROWSER.with_borrow_mut(|browser| {
        let browser = browser.get_or_insert_with(|| {
            // The browser's delegate is unretained, so keep it beside the browser.
            unsafe {
                let delegate: Retained<BrowserDelegate> =
                    msg_send![BrowserDelegate::alloc(main), init];
                let native = ICDeviceBrowser::new();
                native.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                native.setBrowsedDeviceTypeMask(ICDeviceTypeMask(
                    ICDeviceTypeMask::Camera.0 | ICDeviceLocationTypeMask::Local.0,
                ));
                native.start();
                Browser {
                    native,
                    _delegate: delegate,
                }
            }
        });
        unsafe { browser.native.devices() }
            .map(|devices| devices.to_vec())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|device| device.downcast::<ICCameraDevice>().ok())
            .collect()
    })
}

fn camera_id(camera: &ICCameraDevice) -> Option<String> {
    // Include the instance to invalidate catalog entries on replug, even for the same UUID.
    let uuid = unsafe { camera.UUIDString() }?;
    Some(format!("{uuid}:{camera:p}"))
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn discover() -> Result<Vec<Device>, String> {
    Ok(cameras()
        .into_iter()
        .filter_map(|camera| {
            let id = camera_id(&camera)?;
            let name = unsafe { camera.name() }
                .map_or_else(|| "USB camera".into(), |name| name.to_string());
            Some(Device { name, id })
        })
        .collect())
}

#[derive(Default)]
struct SessionState {
    ready: Cell<bool>,
    disconnected: Cell<bool>,
    error: RefCell<Option<String>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SessionState]
    struct SessionDelegate;

    unsafe impl NSObjectProtocol for SessionDelegate {}
    unsafe impl ICDeviceDelegate for SessionDelegate {
        #[unsafe(method(device:didCloseSessionWithError:))]
        fn closed(&self, _: &ICDevice, _: Option<&NSError>) {
            self.ivars().disconnected.set(true);
        }
        #[unsafe(method(didRemoveDevice:))]
        fn removed(&self, _: &ICDevice) {
            self.ivars().disconnected.set(true);
        }
        #[unsafe(method(device:didOpenSessionWithError:))]
        fn opened(&self, _: &ICDevice, error: Option<&NSError>) {
            if let Some(error) = error {
                self.ivars()
                    .error
                    .replace(Some(error.localizedDescription().to_string()));
            }
        }
    }
    unsafe impl ICCameraDeviceDelegate for SessionDelegate {
        #[unsafe(method(cameraDevice:didAddItems:))]
        fn added_items(&self, _: &ICCameraDevice, _: &NSArray<ICCameraItem>) {}
        #[unsafe(method(cameraDevice:didRemoveItems:))]
        fn removed_items(&self, _: &ICCameraDevice, _: &NSArray<ICCameraItem>) {}
        #[unsafe(method(cameraDevice:didReceiveThumbnail:forItem:error:))]
        fn thumbnail(
            &self,
            _: &ICCameraDevice,
            _: Option<&CGImage>,
            _: &ICCameraItem,
            _: Option<&NSError>,
        ) {
        }
        #[unsafe(method(cameraDevice:didReceiveMetadata:forItem:error:))]
        fn metadata(
            &self,
            _: &ICCameraDevice,
            _: Option<&NSDictionary>,
            _: &ICCameraItem,
            _: Option<&NSError>,
        ) {
        }
        #[unsafe(method(cameraDevice:didRenameItems:))]
        fn renamed(&self, _: &ICCameraDevice, _: &NSArray<ICCameraItem>) {}
        #[unsafe(method(cameraDeviceDidChangeCapability:))]
        fn capability(&self, _: &ICCameraDevice) {}
        #[unsafe(method(cameraDevice:didReceivePTPEvent:))]
        fn event(&self, _: &ICCameraDevice, _: &NSData) {}
        #[unsafe(method(deviceDidBecomeReadyWithCompleteContentCatalog:))]
        fn ready(&self, _: &ICCameraDevice) {
            self.ivars().ready.set(true);
        }
        #[unsafe(method(cameraDeviceDidRemoveAccessRestriction:))]
        fn unlocked(&self, _: &ICDevice) {}
        #[unsafe(method(cameraDeviceDidEnableAccessRestriction:))]
        fn locked(&self, _: &ICDevice) {}
    }
);

pub(super) struct Access {
    camera: Retained<ICCameraDevice>,
    delegate: Retained<SessionDelegate>,
    media: Vec<Retained<ICCameraFile>>,
}

impl Drop for Access {
    fn drop(&mut self) {
        // Keep the delegate alive until it is detached. No new calls can target it afterward.
        unsafe {
            self.camera.setDelegate(None);
            self.camera.requestCloseSession();
        }
    }
}

pub(super) async fn scan(
    device: Device,
    options: ScanOptions,
    cancel: Arc<AtomicBool>,
    cx: &AsyncApp,
) -> Result<(Vec<File>, Access), String> {
    let main = MainThreadMarker::new().ok_or("Image Capture needs the main thread.")?;
    let camera = cameras()
        .into_iter()
        .find(|camera| camera_id(camera).as_deref() == Some(&device.id))
        .ok_or("The device disconnected.")?;
    let delegate: Retained<SessionDelegate> = unsafe {
        msg_send![
            super(SessionDelegate::alloc(main).set_ivars(SessionState::default())),
            init
        ]
    };
    let mut access = Access {
        camera,
        delegate,
        media: Vec::new(),
    };
    unsafe {
        access
            .camera
            .setDelegate(Some(ProtocolObject::from_ref(&*access.delegate)));
        access.camera.requestOpenSession();
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let state = access.delegate.ivars();
    loop {
        if cancel.load(Ordering::Relaxed) || state.disconnected.get() {
            return Err("The device disconnected or the scan was cancelled.".into());
        }
        if let Some(error) = state.error.take() {
            return Err(format!(
                "Unlock the device and allow photo access on it. {error}"
            ));
        }
        if state.ready.get() && !unsafe { access.camera.isAccessRestrictedAppleDevice() } {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(
                "Unlock the device and allow photo access on it, then select it again.".into(),
            );
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }

    let mut files = Vec::new();
    let patterns = options.patterns();
    let items = unsafe { access.camera.mediaFiles() }
        .map(|items| items.to_vec())
        .unwrap_or_default();
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            return Err("Device scan cancelled.".into());
        }
        let Ok(file) = item.downcast::<ICCameraFile>() else {
            continue;
        };
        let Some(name) = (unsafe { file.name() }).map(|name| name.to_string()) else {
            continue;
        };
        let size = u64::try_from(unsafe { file.fileSize() }).unwrap_or_default();
        if !options.accepts_device_file(&name, size, &patterns) {
            continue;
        }
        let parent = unsafe { file.parentFolder() };
        if options.hide_folders {
            let mut ancestor = parent.clone();
            let mut hidden = false;
            while let Some(folder) = ancestor {
                if unsafe { folder.name() }.is_some_and(|name| name.to_string().starts_with('.')) {
                    hidden = true;
                    break;
                }
                ancestor = unsafe { folder.parentFolder() };
            }
            if hidden {
                continue;
            }
        }
        let folder = parent
            .as_deref()
            .map_or_else(String::new, |parent| format!("{parent:p}"));
        let id = access.media.len().to_string();
        access.media.push(file);
        files.push(File {
            id,
            folder,
            name,
            size,
        });
    }
    Ok((files, access))
}

impl Access {
    pub(super) async fn download(
        &self,
        transfers: Transfers,
        directory: Arc<tempfile::TempDir>,
        cancel: Arc<AtomicBool>,
        cx: &AsyncApp,
        progress: Arc<Mutex<Progress>>,
    ) -> Downloaded {
        let total = transfers.len();
        let mut output = Downloaded::default();
        for (index, (file, id)) in transfers.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            staging::progress_at(&progress, index, total);
            let result = match staging::destination(&file, id) {
                Ok(id) => {
                    self.download_one(&file, &id, directory.clone(), &cancel, cx)
                        .await
                }
                Err(error) => Err(error),
            };
            staging::record(file, result, &cancel, &mut output);
        }
        output
    }

    async fn download_one(
        &self,
        file: &crate::ingest::Candidate,
        id: &str,
        directory: Arc<tempfile::TempDir>,
        cancel: &AtomicBool,
        cx: &AsyncApp,
    ) -> Result<(), String> {
        let item = id
            .parse::<usize>()
            .ok()
            .and_then(|index| self.media.get(index))
            .ok_or("This item is no longer in the device’s media list.")?;
        let parent = file
            .path
            .parent()
            .and_then(|p| p.to_str())
            .ok_or("Couldn’t represent the temporary download folder.")?;
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(parent), true);
        let name = NSString::from_str(&file.name);
        let no = NSNumber::new_bool(false);
        // Image Capture receives only the private folder and the validated local basename.
        let options: Retained<NSDictionary<ICDownloadOption, AnyObject>> = unsafe {
            NSDictionary::from_slices(
                &[
                    ICDownloadsDirectoryURL,
                    ICSaveAsFilename,
                    ICDeleteAfterSuccessfulDownload,
                    ICOverwrite,
                    ICDownloadSidecarFiles,
                ],
                &[&**url, &**name, &**no, &**no, &**no],
            )
        };
        let (send, receive) = oneshot::channel::<Result<(), String>>();
        let send = Mutex::new(Some(send));
        let block = RcBlock::new(move |_: *mut NSString, error: *mut NSError| {
            // Image Capture can finish on another queue, after cancellation. Keep the folder
            // alive through the callback, and take only plain Rust data off that queue.
            let _directory = &directory;
            let result = match unsafe { error.as_ref() } {
                Some(error) => Err(error.localizedDescription().to_string()),
                None => Ok(()),
            };
            if let Some(send) = send.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = send.send(result);
            }
        });
        let native_progress =
            unsafe { item.requestDownloadWithOptions_completion(Some(&options), &block) };
        let interrupted = async {
            loop {
                if cancel.load(Ordering::Relaxed) || self.delegate.ivars().disconnected.get() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        };
        match future::select(receive, Box::pin(interrupted)).await {
            Either::Left((result, _)) => {
                result.map_err(|_| "The device ended the download.".to_owned())?
            }
            Either::Right(_) => {
                if let Some(progress) = native_progress {
                    progress.cancel();
                }
                unsafe { self.camera.cancelDownload() };
                Err("The device disconnected or the transfer was cancelled.".into())
            }
        }
    }
}
