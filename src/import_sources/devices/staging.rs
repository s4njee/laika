use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::platform;
use crate::ingest::{Candidate, Phase, Progress, ScanOptions};

pub(super) struct File {
    pub(super) id: String,
    pub(super) folder: String,
    pub(super) name: String,
    pub(super) size: u64,
}

pub(crate) struct Listing {
    access: platform::Access,
    directory: Arc<tempfile::TempDir>,
    ids: HashMap<PathBuf, String>,
}

impl Listing {
    pub(super) fn new(
        access: platform::Access,
        mut files: Vec<File>,
        filters: &ScanOptions,
    ) -> Result<(Vec<Candidate>, Self), String> {
        let directory = Arc::new(
            tempfile::Builder::new()
                .prefix("laika-device-")
                .tempdir()
                .map_err(|error| {
                    format!("Couldn’t create temporary storage for the device ({error}).")
                })?,
        );
        files.sort_by(|a, b| (&a.folder, &a.name, &a.id).cmp(&(&b.folder, &b.name, &b.id)));
        let mut folders = HashMap::new();
        let mut used = HashSet::new();
        let mut ids = HashMap::new();
        let mut candidates = Vec::new();
        let patterns = filters.patterns();
        for (index, file) in files.into_iter().enumerate() {
            if !safe_name(&file.name)
                || !filters.accepts_device_file(&file.name, file.size, &patterns)
            {
                continue;
            }
            let next = folders.len();
            let folder = *folders.entry(file.folder).or_insert(next);
            let parent = if used.insert((folder, file.name.to_lowercase())) {
                format!("folder-{folder}")
            } else {
                format!("item-{index}")
            };
            let path = directory.path().join(parent).join(&file.name);
            ids.insert(path.clone(), file.id);
            candidates.push(Candidate {
                path,
                name: file.name,
                size: file.size,
            });
        }
        Ok((
            candidates,
            Self {
                access,
                directory,
                ids,
            },
        ))
    }

    pub(crate) async fn prepare(
        &self,
        chosen: Vec<Candidate>,
        cancel: Arc<AtomicBool>,
        cx: &gpui_pre::AsyncApp,
        progress: Arc<Mutex<Progress>>,
    ) -> (Vec<Candidate>, Vec<(PathBuf, String)>) {
        let transfers = chosen
            .into_iter()
            .map(|file| {
                let id = self.ids.get(&file.path).cloned();
                (file, id)
            })
            .collect();
        self.access
            .download(transfers, self.directory.clone(), cancel, cx, progress)
            .await
    }
}

pub(super) type Transfers = Vec<(Candidate, Option<String>)>;
pub(super) type Downloaded = (Vec<Candidate>, Vec<(PathBuf, String)>);

pub(super) fn progress_at(progress: &Mutex<Progress>, done: usize, total: usize) {
    *progress.lock().unwrap_or_else(|e| e.into_inner()) = Progress {
        phase: Phase::Transferring,
        done,
        total,
    };
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) fn download_all(
    transfers: Transfers,
    cancel: &AtomicBool,
    progress: &Mutex<Progress>,
    mut download: impl FnMut(&Candidate, String) -> Result<(), String>,
) -> Downloaded {
    let total = transfers.len();
    let mut output = Downloaded::default();
    for (index, (file, id)) in transfers.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        progress_at(progress, index, total);
        let result = destination(&file, id).and_then(|id| download(&file, id));
        record(file, result, cancel, &mut output);
    }
    output
}

pub(super) fn destination(file: &Candidate, id: Option<String>) -> Result<String, String> {
    let id = id.ok_or("This item is no longer in the device’s media list.")?;
    std::fs::create_dir_all(file.path.parent().expect("staging path has a parent"))
        .map_err(|error| format!("Couldn’t prepare temporary storage ({error})."))?;
    Ok(id)
}

pub(super) fn record(
    mut file: Candidate,
    result: Result<(), String>,
    cancel: &AtomicBool,
    output: &mut Downloaded,
) {
    let result = result.and_then(|_| {
        let metadata = std::fs::symlink_metadata(&file.path).map_err(|error| error.to_string())?;
        let size = metadata.len();
        // Some devices give no size before opening the object.
        if !metadata.is_file() || size == 0 || (file.size != 0 && size != file.size) {
            return Err("The device sent a different number of bytes than expected. Refresh the list and try again.".into());
        }
        file.size = size;
        Ok(())
    });
    if let Err(error) = result {
        let _ = std::fs::remove_file(&file.path);
        if !cancel.load(Ordering::Relaxed) {
            output.1.push((file.path, error));
        }
    } else {
        output.0.push(file);
    }
}

fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && ![b"COM", b"LPT"].iter().any(|prefix| {
            stem.as_bytes().starts_with(*prefix)
                && matches!(
                    &stem[3..],
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        })
        && Path::new(name).file_name().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_object_names_cannot_escape_or_alias_a_device_path() {
        for name in [
            "",
            "..",
            "../A.jpg",
            "/A.jpg",
            "folder\\A.jpg",
            "C:fake.jpg",
            "COM1.jpg",
            "AUX.jpg",
            "a.jpg.",
            "a\0.jpg",
        ] {
            assert!(!safe_name(name), "{name:?}");
        }
        assert!(safe_name("虹 portrait.jpg"));
    }

    #[test]
    fn a_short_device_transfer_is_reported_and_removed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("IMG_0001.JPG");
        std::fs::write(&path, b"short").unwrap();
        let mut output = Downloaded::default();
        record(
            Candidate {
                name: "IMG_0001.JPG".into(),
                path: path.clone(),
                size: 10,
            },
            Ok(()),
            &AtomicBool::new(false),
            &mut output,
        );
        assert!(output.0.is_empty());
        assert_eq!(output.1[0].0, path);
        assert!(!path.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn downloaded_originals_keep_the_capture_clock_and_use_catalog_duplicate_detection() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let bytes = crate::imaging::exif::tests::capture_jpeg(Some("+12:00"));
        let cancel = AtomicBool::new(false);
        let mut output = Downloaded::default();
        for name in ["IMG_0001.JPG", "RENAMED.JPG"] {
            let path = source.path().join(name);
            std::fs::write(&path, &bytes).unwrap();
            record(
                Candidate {
                    path,
                    name: name.into(),
                    size: bytes.len() as u64,
                },
                Ok(()),
                &cancel,
                &mut output,
            );
        }
        let plan = crate::ingest::Plan {
            mode: crate::ingest::Mode::Copy,
            destination: Some(target.path().to_path_buf()),
            skip_duplicates: true,
            verify: true,
            ..Default::default()
        };
        let report = crate::ingest::run(&output.0, &plan, &Default::default(), &cancel, &|_| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.imported.len(), 1);
        assert_eq!(report.duplicates.len(), 1);
        let file = &report.imported[0];
        assert_eq!(std::fs::read(&file.path).unwrap(), bytes);
        assert_eq!(
            file.info.capture_time.unwrap().offset_seconds(),
            Some(12 * 3600)
        );
        let mut known = crate::ingest::Known::default();
        known.hashes.insert(file.hash.clone());
        let repeat = crate::ingest::run(&output.0, &plan, &known, &cancel, &|_| {});
        assert_eq!(repeat.duplicates.len(), 2);
        assert!(repeat.imported.is_empty());
    }
}
