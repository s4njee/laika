//! Mounted media that can be selected in the Import sheet.

use std::path::{Path, PathBuf};

pub(crate) mod devices;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportSource {
    pub(crate) name: String,
    pub(crate) folder: PathBuf,
    // Keep mount identity as well as the path. Another device can reuse the same mount point.
    mount: PathBuf,
    mount_id: String,
}

impl ImportSource {
    pub(crate) fn card_root(&self) -> Option<&Path> {
        (self.folder != self.mount).then_some(self.mount.as_path())
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.mount) || path.canonicalize().is_ok_and(|p| p.starts_with(&self.mount))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl ImportSource {
    pub(crate) fn mounted(mount: PathBuf, mount_id: String, name: String) -> Self {
        let folder = ["DCIM", "dcim"]
            .into_iter()
            .map(|name| mount.join(name))
            .find(|path| path.is_dir())
            .unwrap_or_else(|| mount.clone());
        Self {
            name,
            folder,
            mount,
            mount_id,
        }
    }

    pub(crate) fn camera_card(&self) -> bool {
        self.card_root().is_some()
    }

    pub(crate) fn eject(&self) -> Result<(), String> {
        if !self.camera_card() || !discover().is_some_and(|sources| sources.contains(self)) {
            return Err("The camera card is no longer at its original mount point.".into());
        }
        #[cfg(target_os = "macos")]
        let output = std::process::Command::new("/usr/sbin/diskutil").arg("eject").arg(&self.mount).output();
        #[cfg(target_os = "linux")]
        let output = {
            let gio = |operation| std::process::Command::new("gio")
                .args(["mount", operation]).arg(&self.mount).output();
            let eject = gio("--eject");
            if eject.as_ref().is_ok_and(|output| !output.status.success())
                && discover().is_some_and(|sources| sources.contains(self))
            {
                // Some card readers can unmount a volume but have no physical eject operation.
                gio("--unmount")
            } else {
                eject
            }
        };
        let output = output.map_err(|error| format!("Couldn’t eject the card ({error})."))?;
        if output.status.success() {
            Ok(())
        } else {
            let reason = String::from_utf8_lossy(&output.stderr);
            Err(if reason.trim().is_empty() {
                "Couldn’t eject the card. Close other apps using it and eject it from the file manager.".into()
            } else {
                format!("Couldn’t eject the card. {}", reason.trim())
            })
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_mounts(table: &[u8], user: Option<&std::ffi::OsStr>) -> Vec<(String, PathBuf)> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::Path;

    let shared = Path::new("/media");
    let media_user = user.map(|name| shared.join(name));
    let run_user = user.map(|name| Path::new("/run/media").join(name));
    table
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            // mountinfo starts with ID, parent ID, device, root and the mount point.
            let mut fields = line.split(|byte| *byte == b' ');
            let id = std::str::from_utf8(fields.next()?).ok()?.to_owned();
            let field = fields.nth(3)?;
            let mut path = Vec::with_capacity(field.len());
            let mut remaining = field;
            while let Some((&byte, rest)) = remaining.split_first() {
                remaining = rest;
                if byte == b'\\'
                    && let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', rest @ ..] =
                        remaining
                {
                    path.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                    remaining = rest;
                } else {
                    path.push(byte);
                }
            }
            let mount = PathBuf::from(OsString::from_vec(path));
            let parent = mount.parent()?;
            (parent == shared
                || Some(parent) == media_user.as_deref()
                || Some(parent) == run_user.as_deref())
            .then_some((id, mount))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn discover() -> Option<Vec<ImportSource>> {
    let table = std::fs::read("/proc/self/mountinfo").ok()?;
    let user = std::env::var_os("USER").or_else(|| std::env::var_os("LOGNAME"));
    let sources = linux_mounts(&table, user.as_deref())
        .into_iter()
        .filter_map(|(id, mount)| {
            let name = mount.file_name()?.to_string_lossy().into_owned();
            mount
                .is_dir()
                .then(|| ImportSource::mounted(mount, id, name))
        })
        .collect();
    Some(sources)
}

#[cfg(target_os = "macos")]
fn discover() -> Option<Vec<ImportSource>> {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{
        NSArray, NSFileManager, NSNumber, NSString, NSURLVolumeIsEjectableKey,
        NSURLVolumeIsInternalKey, NSURLVolumeIsLocalKey, NSURLVolumeIsRemovableKey,
        NSURLVolumeNameKey, NSURLVolumeUUIDStringKey, NSVolumeEnumerationOptions,
    };
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;

    autoreleasepool(|_| {
        // These Foundation constants are valid for the lifetime of the process.
        let (local, internal, removable, ejectable, label, uuid) = unsafe {
            (
                NSURLVolumeIsLocalKey,
                NSURLVolumeIsInternalKey,
                NSURLVolumeIsRemovableKey,
                NSURLVolumeIsEjectableKey,
                NSURLVolumeNameKey,
                NSURLVolumeUUIDStringKey,
            )
        };
        let keys = NSArray::from_slice(&[local, internal, removable, ejectable, label, uuid]);
        let volumes = NSFileManager::defaultManager()
            .mountedVolumeURLsIncludingResourceValuesForKeys_options(
                Some(&keys),
                NSVolumeEnumerationOptions::SkipHiddenVolumes,
            )?;
        let sources = volumes
            .to_vec()
            .into_iter()
            .filter_map(|url| {
                let values = url.resourceValuesForKeys_error(&keys).ok()?;
                let bool_value = |key| {
                    values
                        .objectForKey(key)?
                        .downcast::<NSNumber>()
                        .ok()
                        .map(|n| n.boolValue())
                };
                if bool_value(local) != Some(true)
                    || !(bool_value(internal) == Some(false)
                        || bool_value(removable) == Some(true)
                        || bool_value(ejectable) == Some(true))
                {
                    return None;
                }
                // Copy Foundation's NUL-terminated filesystem path while the URL is alive.
                let bytes =
                    unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) }.to_bytes();
                let mount = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
                let string_value = |key| {
                    values
                        .objectForKey(key)?
                        .downcast::<NSString>()
                        .ok()
                        .map(|s| s.to_string())
                };
                let name = string_value(label)
                    .or_else(|| Some(mount.file_name()?.to_string_lossy().into_owned()))?;
                let id = string_value(uuid).unwrap_or_default();
                Some(ImportSource::mounted(mount, id, name))
            })
            .collect();
        Some(sources)
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl crate::app::Laika {
    pub(crate) fn watch_import_sources(&mut self, cx: &mut gpui_pre::Context<Self>) {
        use std::time::Duration;

        self.tasks.push(cx.spawn(async move |app, cx| {
            loop {
                let found = cx.background_executor().spawn(async { discover() }).await;
                if let Some(mut sources) = found {
                    sources.sort_by(|left, right| {
                        right
                            .camera_card()
                            .cmp(&left.camera_card())
                            .then_with(|| left.name.cmp(&right.name))
                            .then_with(|| left.mount.cmp(&right.mount))
                    });
                    if app
                        .update(cx, |app, cx| app.import_sources_changed(sources, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }

    pub(crate) fn import_sources_changed(
        &mut self,
        sources: Vec<ImportSource>,
        cx: &mut gpui_pre::Context<Self>,
    ) {
        if self.import_sources.as_ref() == Some(&sources) {
            return;
        }
        if let Some((_, view, _)) = &self.import_dialog {
            view.update(cx, |view, cx| view.set_import_sources(sources.clone(), cx));
        }
        let previous = self.import_sources.replace(sources);
        let Some(previous) = previous else { return };
        let arrivals: Vec<_> = self
            .import_sources
            .iter()
            .flatten()
            .filter(|source| source.camera_card() && !previous.contains(source))
            .cloned()
            .collect();
        let open = self.catalog_setting(&crate::settings::IMPORT_OPEN_CARD)
            .unwrap_or_else(|| self.last_import_options().and_then(|options| options["open_card"].as_bool()).unwrap_or(false));
        for card in arrivals {
            if open && self.import_dialog.is_none() && self.db.is_some()
                && self.sample_session.is_none() && !self.welcome_pending && !self.activity.running("Import")
            {
                self.open_import_source(&card, cx);
                continue;
            }
            self.show_notice_with_action(
                format!("Camera card connected · {}", card.name),
                "Import from card",
                move |app, cx| app.open_import_source(&card, cx),
                cx,
            );
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn recognizes_linux_media_mounts_and_decodes_mountinfo_paths() {
        let table = b"1 0 8:1 / / rw - ext4 /dev/sda1 rw\n\
            2 1 8:4 / /run/media/alex/Nikon\\040Card rw - vfat /dev/sdb1 rw\n\
            3 1 8:5 / /media/alex/Backup rw - exfat /dev/sdc1 rw\n\
            4 1 8:6 / /media/Shared\\134USB rw - vfat /dev/sdd1 rw\n\
            5 1 8:7 / /run/media/other/Private rw - vfat /dev/sde1 rw\n";
        let mounts = linux_mounts(table, Some(OsStr::new("alex")));
        assert_eq!(
            mounts,
            [
                ("2".into(), "/run/media/alex/Nikon Card".into()),
                ("3".into(), "/media/alex/Backup".into()),
                ("4".into(), "/media/Shared\\USB".into()),
            ]
        );
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod source_tests {
    use super::*;

    #[test]
    fn camera_cards_scan_dcim_and_other_drives_scan_the_mount() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().to_path_buf();
        let drive = ImportSource::mounted(mount.clone(), "drive".into(), "Drive".into());
        assert_eq!(drive.folder, mount);
        assert!(!drive.camera_card());

        std::fs::create_dir(mount.join("dcim")).unwrap();
        let card = ImportSource::mounted(mount.clone(), "card".into(), "Card".into());
        assert_eq!(card.folder, mount.join("dcim"));
        assert!(card.camera_card());
    }
}
