//! Portable devices expose objects through their host's media service, not disk paths.

use gpui_pre::AsyncApp;
use std::sync::{Arc, atomic::AtomicBool};

use crate::ingest::{Candidate, ScanOptions};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Device {
    pub(crate) name: String,
    id: String,
}

impl Device {
    pub(crate) fn same_device(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod staging;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) use staging::Listing;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) struct Listing;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl Listing {
    pub(crate) async fn prepare(
        &self,
        _: Vec<Candidate>,
        _: Arc<AtomicBool>,
        _: &AsyncApp,
        _: Arc<std::sync::Mutex<crate::ingest::Progress>>,
    ) -> (Vec<Candidate>, Vec<(std::path::PathBuf, String)>) {
        (Vec::new(), Vec::new())
    }
}

pub(crate) async fn scan(
    source: Device,
    options: ScanOptions,
    cancel: Arc<AtomicBool>,
    cx: &AsyncApp,
) -> Result<(Vec<Candidate>, Listing), String> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        let (files, access) = platform::scan(source, options.clone(), cancel, cx).await?;
        let (candidates, listing) = Listing::new(access, files, &options)?;
        Ok((candidates, listing))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (source, options, cancel, cx);
        Err("USB media import is unavailable on this platform.".into())
    }
}

#[cfg(all(
    not(test),
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
impl crate::app::Laika {
    pub(crate) fn watch_import_devices(&mut self, cx: &mut gpui_pre::Context<Self>) {
        use std::time::Duration;

        self.tasks.push(cx.spawn(async move |app, cx| {
            loop {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                let found = cx.update(|_| platform::discover());
                #[cfg(target_os = "windows")]
                let found = cx
                    .background_executor()
                    .spawn(async { platform::discover() })
                    .await;
                if let Ok(mut found) = found {
                    found.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
                    if app
                        .update(cx, |app, cx| {
                            if app.import_devices != found {
                                if let Some((_, view, _)) = &app.import_dialog {
                                    view.update(cx, |view, cx| {
                                        view.set_import_devices(found.clone(), cx)
                                    });
                                }
                                app.import_devices = found;
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }
}
