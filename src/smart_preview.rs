//! Smart previews (L28): a small stand-in for a photo's original, kept beside the catalog, so
//! the photo can still be developed and exported while its file is offline (an unplugged
//! drive, a moved folder).
//!
//! - They live in `<catalog name> Smart Previews/` next to the catalog file, one
//!   `<key>.spreview` per original. (Where there are no files, a browser page, they are kept
//!   under the same names on [`crate::shelf`], and are all there is of a photo handed to the
//!   page: see [`crate::handed`].) The key is the file's path (hashed) or the Photos
//!   library's id for the photo, so virtual copies share one and it is still found when the
//!   file is not. The file's layout is described in [`crate::imaging::proxy`]: at most 2560
//!   pixels on the long side, about a megabyte.
//! - `catalog::load_source` falls back to one when the original isn't there. While the
//!   original is there it is always what is used.
//! - They are built on request (the thumbnail menu's **Build smart previews**, or the import
//!   sheet's checkbox) and removed with **Discard smart previews**. Nothing builds or
//!   removes them on its own.
//! - Under Develop's histogram one line says what is being edited: the original, the
//!   original with a smart preview standing by, the smart preview, or nothing at all.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use gpui_pre::{App, Context, IntoElement, Task, div, prelude::*, px};

use crate::app::Laika;
use crate::catalog::{Origin, PhotoId};
use crate::host;
use crate::imaging::{SourceImage, decode, proxy};
use crate::ui::{palette, theme};

/// A smart preview's long side, at most.
pub const EDGE: u32 = proxy::EDGE;

const EXTENSION: &str = "spreview";

/// The open catalog's smart previews folder.
static ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    /// A folder that stands in for the open catalog's on this thread, so a unit test can try
    /// `load_source` without disturbing the test that runs the whole app.
    static TEST_ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Where a catalog's smart previews are kept: `<catalog name> Smart Previews` beside it.
pub fn folder_for(catalog: &Path) -> PathBuf {
    let stem = catalog.file_stem().map_or_else(|| "Catalog".into(), |s| s.to_string_lossy().into_owned());
    catalog.with_file_name(format!("{stem} Smart Previews"))
}

/// Say where the open catalog's smart previews are (`None` when no catalog is open). The app
/// calls this whenever a catalog opens.
pub fn set_root(root: Option<PathBuf>) {
    *ROOT.write().unwrap_or_else(|e| e.into_inner()) = root;
}

/// Use `root` in place of the open catalog's folder on this thread.
#[cfg(test)]
pub fn set_test_root(root: Option<PathBuf>) {
    TEST_ROOT.with(|slot| *slot.borrow_mut() = root);
}

/// The name a photo's smart preview is filed under: something that stays the same when the
/// original goes offline (unlike `Origin::cache_key`, which follows the file's date). Sample
/// photos have no file to lose, so they have none.
pub fn key(origin: &Origin) -> Option<String> {
    match origin {
        Origin::Sample(_) => None,
        Origin::ApplePhotos { uuid, .. } => Some(format!("apple-{uuid}")),
        Origin::File { path } => {
            let hash = path.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
            });
            Some(format!("file-{hash:016x}"))
        }
    }
}

fn original(origin: &Origin) -> Option<&Path> {
    match origin {
        Origin::Sample(_) => None,
        Origin::File { path } | Origin::ApplePhotos { path, .. } => Some(path),
    }
}

/// What a photo is being edited from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The original, and there is no smart preview.
    Original,
    /// The original; a smart preview is ready for when it goes offline.
    OriginalAndPreview,
    /// The original is offline: the smart preview is what is being edited.
    Preview,
    /// The original is offline and there is no smart preview.
    Missing,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Original => "Original",
            Status::OriginalAndPreview => "Original + smart preview",
            Status::Preview => "Smart preview",
            Status::Missing => "Original is missing",
        }
    }
}

/// A folder of smart previews. Where there are no folders, the same names on the shelf.
#[derive(Clone, Debug)]
pub struct Proxies {
    root: PathBuf,
    shelved: bool,
}

impl Proxies {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), shelved: !host::FILES }
    }

    /// Kept on the shelf whatever the place can do, for a test of that.
    #[cfg(test)]
    pub fn shelved_at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), shelved: true }
    }

    /// The open catalog's.
    pub fn current() -> Option<Self> {
        #[cfg(test)]
        if let Some(root) = TEST_ROOT.with(|slot| slot.borrow().clone()) {
            return Some(Self::at(root));
        }
        ROOT.read().unwrap_or_else(|e| e.into_inner()).clone().map(Self::at)
    }

    /// Where `origin`'s smart preview is, or would be.
    pub fn path_of(&self, origin: &Origin) -> Option<PathBuf> {
        Some(self.root.join(format!("{}.{EXTENSION}", key(origin)?)))
    }

    pub fn has(&self, origin: &Origin) -> bool {
        self.path_of(origin).is_some_and(|path| if self.shelved { crate::shelf::has(&path) } else { path.is_file() })
    }

    /// Build `origin`'s smart preview from its original, replacing any it had. Returns the
    /// file's size in bytes.
    pub fn build(&self, origin: &Origin) -> Result<u64, String> {
        let path = original(origin).ok_or("Sample photos have no file to make a smart preview of")?;
        // The original itself, never an earlier smart preview of it.
        self.put(origin, decode::decode_file(path, Some(EDGE))?)
    }

    /// File `source` as `origin`'s smart preview, taking it down to [`EDGE`] first.
    pub fn put(&self, origin: &Origin, source: SourceImage) -> Result<u64, String> {
        let path = self.path_of(origin).ok_or("Sample photos have no file to make a smart preview of")?;
        let bytes = proxy::encode(&proxy::fit(source, EDGE))?;
        if self.shelved {
            let size = bytes.len() as u64;
            crate::shelf::put(&path, bytes);
            return Ok(size);
        }
        let failed = |e: std::io::Error| format!("Couldn't save the smart preview in {}: {e}", self.root.display());
        std::fs::create_dir_all(&self.root).map_err(failed)?;
        // Under another name first, so a build that is cut short never leaves half a file
        // where a whole one is expected.
        let partial = path.with_extension(format!("{EXTENSION}-{}", std::process::id()));
        std::fs::write(&partial, &bytes).and_then(|_| std::fs::rename(&partial, &path)).map_err(|e| {
            let _ = std::fs::remove_file(&partial);
            failed(e)
        })?;
        Ok(bytes.len() as u64)
    }

    /// `origin`'s smart preview as a develop source, its long side at most `max_edge`.
    pub fn load(&self, origin: &Origin, max_edge: Option<u32>) -> Result<SourceImage, String> {
        let path = self.path_of(origin).ok_or("Sample photos have no smart preview")?;
        if self.shelved {
            let bytes = crate::shelf::get(&path).ok_or("There is no smart preview of this photo")?;
            return proxy::decode(&bytes, max_edge);
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read the smart preview: {e}"))?;
        proxy::decode(&bytes, max_edge)
    }

    /// Remove `origin`'s smart preview. False when it had none.
    pub fn discard(&self, origin: &Origin) -> bool {
        self.path_of(origin).is_some_and(|path| if self.shelved { crate::shelf::remove(&path) } else { std::fs::remove_file(path).is_ok() })
    }

    /// The bytes every smart preview in the folder takes on disk.
    pub fn total_size(&self) -> u64 {
        if self.shelved {
            return crate::shelf::size_in(&self.root);
        }
        let Ok(entries) = std::fs::read_dir(&self.root) else { return 0 };
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|e| e == EXTENSION))
            .filter_map(|entry| entry.metadata().ok())
            .map(|meta| meta.len())
            .sum()
    }

    /// What `origin` would be edited from right now. This looks at the disk (and waits for
    /// a network volume that is slow to answer): call it off the main thread.
    pub fn status(&self, origin: &Origin) -> Status {
        let Some(path) = original(origin) else { return Status::Original };
        match (path.exists(), self.has(origin)) {
            (true, false) => Status::Original,
            (true, true) => Status::OriginalAndPreview,
            (false, true) => Status::Preview,
            (false, false) => Status::Missing,
        }
    }
}

/// The smart preview to use in place of `origin`'s original, if the open catalog has one
/// that can be read. `catalog::load_source` asks when the original isn't there.
pub fn stand_in(origin: &Origin, max_edge: Option<u32>) -> Option<SourceImage> {
    let proxies = Proxies::current()?;
    // Most offline photos have none: don't read what `has` can rule out.
    proxies.has(origin).then(|| proxies.load(origin, max_edge).ok()).flatten()
}

/// What `origin` would be edited from right now, with the open catalog's smart previews.
/// Like [`Proxies::status`], this looks at the disk.
pub fn status(origin: &Origin) -> Status {
    // Pixels fetched for it are what it is edited from, whatever a disk would say.
    match crate::fetched::from(origin) {
        Some(crate::fetched::From::Original) => return Status::Original,
        Some(crate::fetched::From::Preview) => return Status::Preview,
        // Where nothing is read from a disk, a library's photo is on its way from the
        // library, a preview of it first.
        None if !host::FILES && matches!(origin, Origin::ApplePhotos { .. }) => return Status::Preview,
        None => {}
    }
    match (Proxies::current(), original(origin)) {
        (Some(proxies), _) => proxies.status(origin),
        (None, Some(path)) if !path.exists() => Status::Missing,
        (None, _) => Status::Original,
    }
}

/// Whether `origin`'s original is offline and the open catalog's smart preview is what a
/// develop or an export of it gets.
pub fn stands_in(origin: &Origin) -> bool {
    status(origin) == Status::Preview
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

fn previews(count: usize) -> String {
    if count == 1 { "1 smart preview".into() } else { format!("{count} smart previews") }
}

/// What the app keeps about smart previews between frames.
#[derive(Default)]
pub struct SmartPreviews {
    /// What the active photo is being edited from, as last checked. Asking the disk every
    /// frame would stall on a network volume, so the answer is kept until something that
    /// could change it happens.
    pub status: Option<(PhotoId, Status)>,
    /// The photo a check is running for.
    checking: Option<PhotoId>,
    check: Option<Task<()>>,
    /// Builds and discards running in the background.
    pub running: usize,
}

/// What a background build or discard reports back.
struct Outcome {
    done: usize,
    /// Why the first one that failed did, and how many failed in all.
    failed: Option<(String, usize)>,
    total_bytes: u64,
}

impl Outcome {
    /// The toast for a finished build (`built`) or discard.
    fn notice(&self, built: bool) -> String {
        let mut text = match (built, self.done) {
            (true, 0) if self.failed.is_some() => "No smart previews were built".to_string(),
            (true, n) => format!("Built {} · {} on disk", previews(n), megabytes(self.total_bytes)),
            (false, 0) => "None of these photos has a smart preview".to_string(),
            (false, n) => format!("Discarded {}", previews(n)),
        };
        match &self.failed {
            None => {}
            Some((error, 1)) => text.push_str(&format!("; 1 couldn't be built: {error}")),
            Some((error, count)) => text.push_str(&format!("; {count} couldn't be built, the first because: {error}")),
        }
        text
    }
}

impl Laika {
    /// A catalog has just opened: its smart previews are the ones in use from here on.
    pub fn open_smart_previews(&mut self) {
        set_root(Some(folder_for(&self.catalog_path)));
        self.smart = SmartPreviews::default();
    }

    /// Check what the active photo is edited from when it is a photo not yet checked.
    /// Called every frame; it only looks at the disk when the selection has changed.
    pub fn sync_source_status(&mut self, cx: &mut Context<Self>) {
        let id = self.selected;
        let known = self.smart.status.is_some_and(|(photo, _)| photo == id) || self.smart.checking == Some(id);
        if !known {
            self.refresh_source_status(cx);
        }
    }

    /// Look again at what the active photo is edited from: its file or its smart preview
    /// may have come or gone. The disk is asked in the background.
    pub fn refresh_source_status(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let id = self.selected;
        let origin = self.catalog.photo(id).origin.clone();
        if matches!(origin, Origin::Sample(_)) {
            // Nothing to ask the disk about.
            (self.smart.status, self.smart.checking, self.smart.check) = (Some((id, Status::Original)), None, None);
            return;
        }
        self.smart.checking = Some(id);
        let job = cx.background_executor().spawn(async move { status(&origin) });
        // A newer check replaces this task, which stops the older one reporting.
        self.smart.check = Some(cx.spawn(async move |this, cx| {
            let status = job.await;
            this.update(cx, |this, cx| {
                this.smart.checking = None;
                // Every develop asks again; only an answer that differs needs a repaint.
                if this.smart.status.replace((id, status)) != Some((id, status)) {
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Whether the active photo's original was offline when last checked. Full-resolution
    /// zoom has nothing to read then.
    pub fn original_offline(&self) -> bool {
        self.smart.status.is_some_and(|(photo, status)| photo == self.selected && matches!(status, Status::Preview | Status::Missing))
    }

    /// The line under Develop's histogram: what the photo is being edited from.
    pub fn render_source_status(&self, cx: &App) -> impl IntoElement + use<> {
        let (p, t) = (palette(cx), theme(cx));
        let status = self.smart.status.filter(|(photo, _)| *photo == self.selected).map(|(_, status)| status);
        div()
            .debug_selector(|| "source-status".into())
            // The line keeps its place while the answer is on its way.
            .min_h(px(t.typography.caption * 1.5))
            .text_size(px(t.typography.caption))
            .text_color(p.text_muted)
            .child(status.map_or("", Status::label))
    }

    /// The originals behind `ids`, once each: virtual copies share a file, and sample
    /// photos have none.
    fn originals_of(&self, ids: &[PhotoId]) -> Vec<Origin> {
        let mut seen = std::collections::HashSet::new();
        ids.iter()
            .filter(|id| self.catalog.contains(**id))
            .map(|id| &self.catalog.photo(*id).origin)
            .filter(|origin| key(origin).is_some_and(|key| seen.insert(key)))
            .cloned()
            .collect()
    }

    /// Whether any of `ids` has a file a smart preview could stand in for.
    pub fn can_have_smart_previews(&self, ids: &[PhotoId]) -> bool {
        ids.iter().any(|id| self.catalog.contains(*id) && key(&self.catalog.photo(*id).origin).is_some())
    }

    /// Build smart previews for these photos in the background, and say how it went.
    pub fn build_smart_previews(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        let originals = self.originals_of(&ids);
        self.build_smart_previews_for(originals, cx);
    }

    /// Build smart previews for these originals in the background (after an import, before
    /// its photos need looking up).
    pub fn build_smart_previews_for(&mut self, originals: Vec<Origin>, cx: &mut Context<Self>) {
        // A smart preview is a file beside the catalog.
        if !host::FILES {
            return;
        }
        let Some(proxies) = Proxies::current().filter(|_| !originals.is_empty()) else { return };
        if originals.len() > 1 {
            self.show_notice(format!("Building {}…", previews(originals.len())), cx);
        }
        self.run_smart_previews(proxies, originals, true, cx);
    }

    /// Remove these photos' smart previews in the background.
    pub fn discard_smart_previews(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        if !host::FILES {
            return;
        }
        let originals = self.originals_of(&ids);
        let Some(proxies) = Proxies::current().filter(|_| !originals.is_empty()) else { return };
        self.run_smart_previews(proxies, originals, false, cx);
    }

    /// The folder is the one that was open when the work was asked for: a catalog opened
    /// meanwhile doesn't get another catalog's previews.
    fn run_smart_previews(&mut self, proxies: Proxies, originals: Vec<Origin>, build: bool, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.smart.running += 1;
        let job = cx.background_executor().spawn(async move {
            let mut outcome = Outcome { done: 0, failed: None, total_bytes: 0 };
            for origin in &originals {
                let result = if build { proxies.build(origin).map(|_| true) } else { Ok(proxies.discard(origin)) };
                match (result, &mut outcome.failed) {
                    (Ok(true), _) => outcome.done += 1,
                    (Ok(false), _) => {}
                    (Err(_), Some((_, count))) => *count += 1,
                    (Err(error), failed) => *failed = Some((error, 1)),
                }
            }
            outcome.total_bytes = proxies.total_size();
            outcome
        });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.finish_smart_previews(outcome, build, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_smart_previews(&mut self, outcome: Outcome, built: bool, cx: &mut Context<Self>) {
        self.smart.running = self.smart.running.saturating_sub(1);
        self.show_notice(outcome.notice(built), cx);
        // A photo that was being edited from the smart preview just discarded has nothing
        // behind it now: develop it again so that shows.
        if !built && self.smart.status == Some((self.selected, Status::Preview)) {
            self.preview.photo = None;
            self.request_develop(cx);
        }
        self.refresh_source_status(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::load_source;
    use crate::imaging::Settings;
    use crate::imaging::proxy::tests::{coarse_difference, difference, eight_bit, raw_like, strong_edit};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-smart-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_folder_sits_beside_the_catalog() {
        assert_eq!(
            folder_for(Path::new("/Users/x/Pictures/Trips.laika")),
            PathBuf::from("/Users/x/Pictures/Trips Smart Previews")
        );
        assert_eq!(folder_for(Path::new("/a/catalog.sqlite")), PathBuf::from("/a/catalog Smart Previews"));
    }

    #[test]
    fn notices_say_what_happened() {
        let outcome = |done, failed: Option<(&str, usize)>| Outcome {
            done,
            failed: failed.map(|(error, count)| (error.to_string(), count)),
            total_bytes: 3 * 1_048_576 / 2,
        };
        assert_eq!(outcome(1, None).notice(true), "Built 1 smart preview · 1.5 MB on disk");
        assert_eq!(outcome(12, None).notice(true), "Built 12 smart previews · 1.5 MB on disk");
        assert_eq!(
            outcome(2, Some(("a.nef isn't on this Mac.", 1))).notice(true),
            "Built 2 smart previews · 1.5 MB on disk; 1 couldn't be built: a.nef isn't on this Mac."
        );
        assert!(outcome(0, Some(("gone", 3))).notice(true).starts_with("No smart previews were built; 3 couldn't be built"));
        assert_eq!(outcome(3, None).notice(false), "Discarded 3 smart previews");
        assert_eq!(outcome(0, None).notice(false), "None of these photos has a smart preview");
    }

    #[test]
    fn keys_outlive_the_file() {
        let dir = temp_dir("keys");
        let path = dir.join("a.jpg");
        let origin = Origin::File { path: path.clone() };
        let before = key(&origin).unwrap();
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(key(&origin).unwrap(), before, "the same with and without the file");
        assert_ne!(key(&Origin::File { path: dir.join("b.jpg") }).unwrap(), before);
        assert_eq!(key(&Origin::ApplePhotos { uuid: "ABC".into(), path }).unwrap(), "apple-ABC");
        assert_eq!(key(&Origin::Sample(3)), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn put_has_load_discard_and_size() {
        let dir = temp_dir("store");
        let proxies = Proxies::at(dir.join("Trips Smart Previews"));
        let origin = Origin::File { path: dir.join("DSC_0001.NEF") };
        assert!(!proxies.has(&origin) && proxies.total_size() == 0);
        assert!(proxies.load(&origin, None).is_err() && !proxies.discard(&origin));
        assert_eq!(proxies.status(&origin), Status::Missing);

        // A 3000 px "RAW": its smart preview is 2560 px and says so in `scale`.
        let written = proxies.put(&origin, raw_like(3000, 2000)).unwrap();
        assert!(proxies.has(&origin));
        assert_eq!(proxies.total_size(), written);
        assert_eq!(proxies.status(&origin), Status::Preview);
        let loaded = proxies.load(&origin, None).unwrap();
        assert_eq!((loaded.width, loaded.height), (2560, 1707));
        assert!((loaded.scale - 2560.0 / 3000.0).abs() < 1e-6);
        assert_eq!(loaded.as_shot, Some((5200.0, 12.0)));
        assert_eq!(loaded.shot.as_ref().map(|s| s.lens.as_str()), Some("AF-S Nikkor 24-70mm f/2.8G ED"));
        // It develops like the original taken down to the same size, edited hard or not.
        let original = proxy::fit(raw_like(3000, 2000), EDGE);
        for settings in [Settings::default(), strong_edit()] {
            let (mean, p99) = difference(&original, &loaded, &settings);
            assert!(mean < 2.0 && p99 <= 6, "mean {mean:.3}, p99 {p99}");
        }
        // A smaller edge downsizes; `scale` is still against the original.
        let small = proxies.load(&origin, Some(600)).unwrap();
        assert_eq!((small.width, small.height), (600, 400));
        assert!((small.scale - 0.2).abs() < 1e-3);

        // A second photo, 8-bit and already small: stored at its own size.
        let other = Origin::ApplePhotos { uuid: "8F1C".into(), path: dir.join("gone.heic") };
        let second = proxies.put(&other, eight_bit(900, 600)).unwrap();
        let loaded = proxies.load(&other, None).unwrap();
        assert_eq!((loaded.width, loaded.height, loaded.scale), (900, 600, 1.0));
        assert!(loaded.linear.is_none());
        assert_eq!(proxies.total_size(), written + second);
        // Building again replaces, and leaves nothing half-written behind.
        proxies.put(&other, eight_bit(900, 600)).unwrap();
        assert_eq!(std::fs::read_dir(&proxies.root).unwrap().count(), 2);

        assert!(proxies.discard(&origin) && !proxies.has(&origin) && !proxies.discard(&origin));
        assert_eq!(proxies.total_size(), second);
        assert_eq!(proxies.status(&origin), Status::Missing);
        // Sample photos have nothing to stand in for.
        assert_eq!(proxies.status(&Origin::Sample(0)), Status::Original);
        assert!(proxies.build(&Origin::Sample(0)).is_err() && proxies.path_of(&Origin::Sample(0)).is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn load_source_falls_back_when_the_original_is_gone() {
        let dir = temp_dir("fallback");
        set_test_root(Some(dir.join("catalog Smart Previews")));
        let proxies = Proxies::current().unwrap();
        // A real file, larger than a smart preview.
        let path = dir.join("frame.jpg");
        let picture = eight_bit(3000, 2000);
        image::RgbImage::from_raw(3000, 2000, picture.rgb).unwrap().save(&path).unwrap();
        let origin = Origin::File { path: path.clone() };
        assert_eq!(proxies.status(&origin), Status::Original);
        assert!(!stands_in(&origin));

        let bytes = proxies.build(&origin).unwrap();
        assert!(bytes < 1_200_000, "{bytes} bytes");
        assert_eq!(proxies.status(&origin), Status::OriginalAndPreview);
        // With the original there, it is what loads: all 3000 pixels of it.
        let full = load_source(&origin, None).unwrap();
        assert_eq!((full.width, full.height, full.scale), (3000, 2000, 1.0));
        let at_edge = load_source(&origin, Some(EDGE)).unwrap();

        std::fs::remove_file(&path).unwrap();
        assert_eq!(proxies.status(&origin), Status::Preview);
        assert!(stands_in(&origin));
        let stand_in = load_source(&origin, None).expect("the smart preview stands in");
        assert_eq!((stand_in.width, stand_in.height), (2560, 1707));
        assert!((stand_in.scale - 2560.0 / 3000.0).abs() < 1e-3, "{}", stand_in.scale);
        // The same picture the original gave at that size.
        let (mean, p99) = difference(&at_edge, &stand_in, &Settings::default());
        assert!(mean < 2.0 && p99 <= 6, "mean {mean:.3}, p99 {p99}");
        let small = load_source(&origin, Some(1800)).unwrap();
        assert_eq!((small.width, small.height), (1800, 1200));
        assert!((small.scale - 0.6).abs() < 1e-3);

        // Without one, the original's own error comes back.
        assert!(proxies.discard(&origin));
        let error = load_source(&origin, None).err().expect("nothing to load");
        assert!(error.contains("frame.jpg isn't on this Mac"), "{error}");
        // A damaged one is no stand-in either.
        std::fs::write(proxies.path_of(&origin).unwrap(), b"SPSMART1 and then nothing").unwrap();
        assert!(load_source(&origin, None).is_err_and(|e| e.contains("isn't on this Mac")));
        // Nor is another catalog's, or none being open.
        set_test_root(None);
        std::fs::remove_dir_all(dir).ok();
    }

    /// Full-resolution zoom and the Detail pane read the original directly: with it gone
    /// they must fail, quietly and at once, rather than hang or return something.
    #[cfg(target_os = "macos")]
    #[test]
    fn full_resolution_regions_of_a_missing_original_fail_at_once() {
        let missing = std::env::temp_dir().join(format!("laika-smart-missing-{}.jpg", std::process::id()));
        assert!(crate::imaging::tiles::level_size(&missing, 0).is_err());
        assert!(crate::imaging::tiles::render_region(&missing, 0, 0, 0, 64, 64).is_err());
        assert!(crate::imaging::tiles::level_size(&missing.with_extension("nef"), 0).is_err());
    }

    /// Builds a smart preview of every RAW in `$RAW_SAMPLES` (into the temp folder; the
    /// samples are only read) and prints its size, how long it took, and how far a develop
    /// of it is from a develop of the original decoded at the same size.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn smart_previews_of_the_raw_samples() {
        let samples = PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> =
            std::fs::read_dir(&samples).unwrap().map(|e| e.unwrap().path()).filter(|p| crate::imaging::raw::is_raw(p)).collect();
        files.sort();
        assert!(!files.is_empty());
        let dir = temp_dir("raw-samples");
        let proxies = Proxies::at(&dir);
        for path in files {
            let origin = Origin::File { path: path.clone() };
            let started = std::time::Instant::now();
            let original = decode::decode_file(&path, Some(EDGE)).unwrap();
            let decoded = started.elapsed();
            let peak = original.linear.as_ref().unwrap().iter().copied().fold(0f32, f32::max);
            let started = std::time::Instant::now();
            let bytes = proxies.build(&origin).unwrap();
            let built = started.elapsed();
            let started = std::time::Instant::now();
            let loaded = proxies.load(&origin, None).unwrap();
            let read = started.elapsed();
            assert_eq!((loaded.width, loaded.height), (original.width, original.height));
            assert_eq!(loaded.scale, original.scale);
            assert_eq!(loaded.as_shot, original.as_shot);
            assert_eq!(loaded.shot.as_deref(), original.shot.as_deref());
            assert_eq!(loaded.reference.is_some(), original.reference.is_some());
            let (mean, p99) = difference(&original, &loaded, &Settings::default());
            let (strong_mean, strong_p99) = difference(&original, &loaded, &strong_edit());
            let (coarse, coarse_p99) = coarse_difference(&original, &loaded, &Settings::default());
            let (strong_coarse, strong_coarse_p99) = coarse_difference(&original, &loaded, &strong_edit());
            println!(
                "{:<14} {}×{} scale {:.3} peak {peak:5.2} · {:>7} bytes · build {built:.0?} (decode alone {decoded:.0?}) · load {read:.0?}\n\
                 {:<14} default: mean {mean:.2} p99 {p99}, in 8×8 blocks mean {coarse:.2} p99 {coarse_p99:.2} · \
                 strong edit: mean {strong_mean:.2} p99 {strong_p99}, in 8×8 blocks mean {strong_coarse:.2} p99 {strong_coarse_p99:.2}",
                path.file_name().unwrap().to_string_lossy(),
                loaded.width,
                loaded.height,
                loaded.scale,
                bytes,
                "",
            );
            // A megabyte or so; a high-ISO frame's grain costs more, and is the one thing a
            // smart preview doesn't keep pixel for pixel. Tone and colour it does.
            assert!(bytes < 3_000_000, "{bytes} bytes");
            assert!(mean < 5.0 && strong_mean < 5.0, "mean {mean:.2} and {strong_mean:.2}");
            assert!(coarse < 0.5 && strong_coarse < 0.5, "in blocks: mean {coarse:.2} and {strong_coarse:.2}");
        }
        println!("{} in all", megabytes(proxies.total_size()));
        std::fs::remove_dir_all(dir).ok();
    }
}
