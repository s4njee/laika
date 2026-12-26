//! GVfs handles the USB protocols and device authorization.

use std::collections::{BTreeMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use gio::{self, prelude::*};
use gpui_pre::{AsyncApp, Task};

use super::{
    Device,
    staging::{self, Downloaded, File, Transfers},
};
use crate::ingest::{Progress, ScanOptions};

thread_local! {
    static MONITOR: gio::VolumeMonitor = gio::VolumeMonitor::get();
}

fn media_uri(file: &gio::File) -> Option<String> {
    let uri = file.uri();
    ["mtp://", "gphoto2://", "afc://"]
        .iter()
        .any(|prefix| uri.starts_with(prefix))
        .then(|| uri.trim_end_matches('/').to_owned())
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn discover() -> Result<Vec<Device>, String> {
    MONITOR.with(|monitor| {
        // GVfs sends volume changes through GLib. GPUI owns the UI event loop.
        let context = gio::glib::MainContext::default();
        for _ in 0..32 {
            if !context.iteration(false) {
                break;
            }
        }
        let mut devices = BTreeMap::new();
        for volume in monitor.volumes() {
            if let Some(id) = volume.activation_root().as_ref().and_then(media_uri) {
                devices.insert(id, volume.name().to_string());
            }
        }
        for mount in monitor.mounts() {
            if let Some(id) = media_uri(&mount.root()) {
                devices.insert(id, mount.name().to_string());
            }
        }
        Ok(devices
            .into_iter()
            .map(|(id, name)| Device { name, id })
            .collect())
    })
}

pub(super) struct Access;

pub(super) async fn scan(
    device: Device,
    options: ScanOptions,
    cancel: Arc<AtomicBool>,
    cx: &AsyncApp,
) -> Result<(Vec<File>, Access), String> {
    let cancellable = gio::Cancellable::new();
    let _cancel_watch = watch_cancel(cx, cancel, cancellable.clone());
    cx.background_executor()
        .spawn(async move {
            scan_device(&device.id, &options, &cancellable).map(|files| (files, Access))
        })
        .await
}

fn scan_device(
    uri: &str,
    options: &ScanOptions,
    cancel: &gio::Cancellable,
) -> Result<Vec<File>, String> {
    let root = gio::File::for_uri(uri);
    let context = gio::glib::MainContext::new();
    // Mount on demand after the user selects a device in Import.
    let mounted = context
        .with_thread_default(|| {
            context.block_on(async {
                let (send, receive) = futures::channel::oneshot::channel();
                root.mount_enclosing_volume(
                    gio::MountMountFlags::NONE,
                    gio::MountOperation::NONE,
                    Some(cancel),
                    move |result| {
                        let _ = send.send(result);
                    },
                );
                receive.await.map_err(|error| error.to_string())
            })
        })
        .map_err(|error| error.to_string())??;
    if let Err(error) = mounted
        && !error.matches(gio::IOErrorEnum::AlreadyMounted)
    {
        return Err(format!(
            "Unlock the device and choose File Transfer or Photo Transfer on it. {error}"
        ));
    }

    let mut queue = vec![root];
    let mut visited = HashSet::new();
    let mut files = Vec::new();
    while let Some(folder) = queue.pop() {
        let parent = folder.uri().to_string();
        if !visited.insert(parent.clone()) {
            continue;
        }
        let entries = folder
            .enumerate_children(
                "standard::name,standard::type,standard::size",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                Some(cancel),
            )
            .map_err(|error| format!("Couldn’t list device files. {error}"))?;
        while let Some(info) = entries
            .next_file(Some(cancel))
            .map_err(|error| error.to_string())?
        {
            let name = info.name().to_string_lossy().into_owned();
            let child = entries.child(&info);
            match info.file_type() {
                gio::FileType::Directory if !(options.hide_folders && name.starts_with('.')) => {
                    queue.push(child)
                }
                gio::FileType::Regular => files.push(File {
                    id: child.uri().to_string(),
                    folder: parent.clone(),
                    name,
                    size: u64::try_from(info.size()).unwrap_or_default(),
                }),
                _ => {}
            }
        }
    }
    Ok(files)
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
        let cancellable = gio::Cancellable::new();
        let _cancel_watch = watch_cancel(cx, cancel.clone(), cancellable.clone());
        cx.background_executor()
            .spawn(async move {
                let _directory = directory;
                staging::download_all(transfers, &cancel, &progress, |file, uri| {
                    gio::File::for_uri(&uri)
                        .copy(
                            &gio::File::for_path(&file.path),
                            gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
                            Some(&cancellable),
                            None,
                        )
                        .map_err(|error| format!("Couldn’t read the file from the device. {error}"))
                })
            })
            .await
    }
}

fn watch_cancel(cx: &AsyncApp, cancel: Arc<AtomicBool>, target: gio::Cancellable) -> Task<()> {
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        while !cancel.load(Ordering::Relaxed) {
            executor.timer(Duration::from_millis(100)).await;
        }
        target.cancel();
    })
}
