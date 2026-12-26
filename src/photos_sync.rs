//! Following an Apple Photos library: a catalog that was told to keeps up with the library
//! it imported from.
//!
//! It goes one way. The library is read (`apple_photos`, which never writes to it) when the
//! catalog opens and whenever the library's database has changed, and what was read is
//! compared with the catalog:
//!
//! - photos the library has gained come into the catalog;
//! - photos it has lost (deleted there, or in its Recently Deleted) stay in the catalog with
//!   their edits, and show under Missing photos;
//! - an original the library now keeps somewhere else is followed there;
//! - the collections made from its albums follow the albums: their names, what is in them,
//!   and which there are.
//!
//! A photo's title, caption, keywords and pick are copied when it comes in and are the
//! catalog's own from then on, so nothing done here is ever undone by the library. A photo
//! taken out of the catalog by hand stays out ([`Followed::left_out`]).
//!
//! On a Mac the library is read where it lies, and watched. A page reaches it through a
//! folder its visitor chose (`photos_page`), reads it when the page opens and when asked,
//! and fetches each photo's pixels as they are wanted: Photos' own previews for the grid
//! and for a first look, the original (a RAW decoded here) for Develop and for export.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_pre::{AnyElement, Context, Task};
use web_time::Instant;

use crate::app::Laika;
use crate::apple_photos::{LibraryContents, ReadError, Stamp};
use crate::catalog::{Collection, Followed, Origin, Photo, PhotoId, Source};
use crate::importer::map_library;

/// How often the library's database is looked at for a change.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// A library that keeps changing (Photos is importing, or working through its own chores)
/// is read anyway once it has differed from what was read for this long.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const RESTLESS: Duration = Duration::from_secs(60);

/// The collections made from a library's albums are known by this start of their ids.
const ALBUM: &str = "apple:";

/// What reading the library found that the catalog doesn't have yet.
pub struct Changes {
    /// Photos the library has and the catalog didn't.
    pub added: Vec<Photo>,
    /// Originals the library keeps somewhere other than where the catalog has them, by the
    /// library's id for the photo.
    pub moved: HashMap<String, PathBuf>,
    /// The catalog's photos the library no longer has, by the library's id.
    pub gone: HashSet<String>,
    /// The library's albums as they are now.
    pub collections: Vec<Collection>,
}

/// Compare what a library holds with the catalog's photos from it (`known`: each by the
/// library's id, with the catalog's id for it and where its original was). New photos are
/// numbered from `first_id`.
pub fn compare(
    library: &Path,
    contents: LibraryContents,
    known: &HashMap<String, (PhotoId, PathBuf)>,
    left_out: &BTreeSet<String>,
    first_id: PhotoId,
    batch: usize,
) -> Changes {
    let held: HashMap<&str, &Path> = contents.photos.iter().map(|asset| (asset.uuid.as_str(), asset.original.as_path())).collect();
    // Only photos that were in this library can have left it: one from another library is
    // not this one's to miss.
    let gone = known.iter().filter(|(uuid, (_, path))| path.starts_with(library) && !held.contains_key(uuid.as_str())).map(|(uuid, _)| uuid.clone()).collect();
    let moved = known
        .iter()
        .filter_map(|(uuid, (_, path))| {
            let original = *held.get(uuid.as_str())?;
            (original != path.as_path()).then(|| (uuid.clone(), original.to_path_buf()))
        })
        .collect();
    let existing = known.iter().map(|(uuid, (id, _))| (uuid.clone(), *id)).collect();
    let import = map_library(library, contents, &existing, left_out, first_id, batch);
    Changes { added: import.photos, moved, gone, collections: import.collections }
}

/// Where following a library has got to.
#[derive(Default)]
pub struct PhotosSync {
    /// The library's database as it stood when it was last read.
    read_at: Option<Stamp>,
    /// As it stood at the last look, and since when it has differed from what was read.
    seen: Option<Stamp>,
    changed_since: Option<Instant>,
    /// The library is being read now.
    pub reading: bool,
    /// When the library was last read through.
    pub last: Option<chrono::DateTime<chrono::Local>>,
    /// Why the last reading failed, and whether Full Disk Access would mend it.
    pub error: Option<(String, bool)>,
    /// The looking, which stops when this goes.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    watch: Option<Task<()>>,
    /// A page has to ask its visitor before it may read the library again.
    #[cfg(target_family = "wasm")]
    pub asks: bool,
    /// Photos whose pixels are on their way from the library, and those whose original is.
    #[cfg(target_family = "wasm")]
    fetching: HashSet<PhotoId>,
    #[cfg(target_family = "wasm")]
    raising: HashSet<PhotoId>,
    /// Photos nothing could be fetched for, and those whose original can't be read here
    /// (an HEIC, in a browser): they are not tried again at every develop.
    #[cfg(target_family = "wasm")]
    unfetched: HashSet<PhotoId>,
    #[cfg(target_family = "wasm")]
    unraised: HashSet<PhotoId>,
}

/// What the Catalogs dialog shows of the library a catalog follows.
#[derive(Clone)]
pub struct Following {
    pub library: String,
    /// How up to date the catalog is with it, in a line.
    pub standing: String,
    pub error: Option<(String, bool)>,
    pub reading: bool,
}

impl Laika {
    /// The followed library and how following it stands, for the Catalogs dialog.
    pub fn following(&self) -> Option<Following> {
        let followed = self.catalog.follows.as_ref()?;
        let sync = &self.photos_sync;
        let library = Path::new(&followed.library);
        let photos = self.catalog.photos().iter().filter(|photo| matches!(&photo.origin, Origin::ApplePhotos { path, .. } if path.starts_with(library))).count();
        let photos = if photos == 1 { "1 photo".to_string() } else { format!("{photos} photos") };
        let mut standing = match (&sync.last, sync.reading) {
            (_, true) => "Reading the library…".to_string(),
            (Some(last), _) => format!("{photos} from it, up to date at {}", last.format("%H:%M")),
            (None, _) => format!("{photos} from it, not read yet"),
        };
        let gone = self.catalog.gone_from_library.len();
        if gone > 0 && !sync.reading {
            standing.push_str(&format!(" · {gone} no longer there"));
        }
        Some(Following { library: followed.library.clone(), standing, error: sync.error.clone(), reading: sync.reading })
    }

    /// The library the open catalog follows.
    pub fn followed_library(&self) -> Option<PathBuf> {
        self.catalog.follows.as_ref().map(|followed| PathBuf::from(&followed.library))
    }

    /// A catalog has been opened: if it follows a library, read the library now, and keep an
    /// eye on it from here on.
    pub fn watch_photos_library(&mut self, cx: &mut Context<Self>) {
        self.photos_sync = PhotosSync::default();
        crate::fetched::clear();
        if self.catalog.follows.is_none() {
            return;
        }
        // A page reads the library when it opens and when asked. Each reading goes through
        // the whole database on the page's one thread, which is too much to do every time
        // Photos writes to it.
        #[cfg(target_family = "wasm")]
        self.reopen_library(cx);
        #[cfg(not(target_family = "wasm"))]
        if crate::host::PHOTOS_LIBRARY {
            self.sync_photos_library(cx);
            self.photos_sync.watch = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(LOOK_EVERY).await;
                    let Ok(Some(library)) = this.update(cx, |this, _| this.followed_library()) else { break };
                    let stamp = cx.background_executor().spawn(async move { crate::apple_photos::stamp(&library) }).await;
                    if this.update(cx, |this, cx| this.library_seen(stamp, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// The library's database was looked at. It is read once it has changed and come to
    /// rest: Photos writes to it in bursts, and each reading goes through the whole of it.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    fn library_seen(&mut self, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        // A library that can't be seen has nothing new to say. The reading that found that
        // out has said why.
        let Some(stamp) = stamp else { return };
        let sync = &mut self.photos_sync;
        if sync.reading {
            return;
        }
        if sync.read_at.as_ref() == Some(&stamp) {
            (sync.seen, sync.changed_since) = (Some(stamp), None);
            return;
        }
        let now = Instant::now();
        let since = *sync.changed_since.get_or_insert(now);
        let at_rest = sync.seen.as_ref() == Some(&stamp);
        sync.seen = Some(stamp);
        if at_rest || now.duration_since(since) >= RESTLESS {
            self.sync_photos_library(cx);
        }
    }

    /// Read the followed library in the background, and bring the catalog up to it.
    pub fn sync_photos_library(&mut self, cx: &mut Context<Self>) {
        let Some(followed) = self.catalog.follows.clone() else { return };
        // An import is giving out photo ids: the next look finds the library still unread.
        if self.photos_sync.reading || self.importing {
            return;
        }
        self.photos_sync.reading = true;
        let library = PathBuf::from(&followed.library);
        let ids = self.catalog.library_photos();
        let known: HashMap<String, (PhotoId, PathBuf)> = ids
            .into_iter()
            .filter_map(|(uuid, id)| match &self.catalog.photo(id).origin {
                Origin::ApplePhotos { path, .. } => Some((uuid, (id, path.clone()))),
                _ => None,
            })
            .collect();
        let first_id = self.catalog.next_id();
        let batch = self.catalog.next_batch;
        let generation = self.generation;
        let started = Instant::now();
        let left_out = followed.left_out.clone();
        // (The stamp is taken before the reading: a change during it is then seen as one
        // after it.)
        #[cfg(not(target_family = "wasm"))]
        let treatment = crate::develop_defaults::ImportDevelop::new(self);
        #[cfg(not(target_family = "wasm"))]
        let credit = crate::metadata_policy::ImportCredit::for_app(self);
        #[cfg(not(target_family = "wasm"))]
        let job = cx.background_executor().spawn(async move {
            let stamp = crate::apple_photos::stamp(&library);
            let read = crate::apple_photos::read_library(&library).map(|contents| {
                let mut changes = compare(&library, contents, &known, &left_out, first_id, batch);
                for photo in &mut changes.added {
                    treatment.initialize_photo(photo);
                    credit.apply(photo);
                }
                changes
            });
            (stamp, read)
        });
        // A page has the browser read it, here on its one thread.
        #[cfg(target_family = "wasm")]
        let job = async move {
            let name = library.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let stamp = crate::photos_page::stamp().await;
            let read = crate::photos_page::read_library(&name).await.map(|contents| compare(&library, contents, &known, &left_out, first_id, batch));
            (stamp, read)
        };
        cx.spawn(async move |this, cx| {
            let (stamp, read) = job.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return; // From a catalog that has since been closed.
                }
                this.photos_sync.reading = false;
                match read {
                    // The catalog changed while the library was read (photos came in, one was
                    // taken out, the library was let go of): what was found is of the catalog
                    // as it was, so the library is read again.
                    Ok(_) if this.catalog.next_id() != first_id || this.catalog.follows.as_ref() != Some(&followed) => this.sync_photos_library(cx),
                    Ok(changes) => {
                        log::info!("the library read in {:?}: {} new, {} gone, {} moved", started.elapsed(), changes.added.len(), changes.gone.len(), changes.moved.len());
                        this.take_library_changes(stamp, changes, cx)
                    }
                    Err(error) => this.library_unread(stamp, error, cx),
                }
                this.refresh_catalog_panel(cx);
            })
            .ok();
        })
        .detach();
        self.refresh_catalog_panel(cx);
    }

    /// The library couldn't be read. It is tried again when its database next changes, and
    /// said once, not at every try.
    fn library_unread(&mut self, stamp: Option<Stamp>, error: ReadError, cx: &mut Context<Self>) {
        let needs_access = matches!(error, ReadError::PermissionDenied(_));
        let message = error.to_string();
        let said = self.photos_sync.error.as_ref().is_some_and(|(before, _)| *before == message);
        self.photos_sync.read_at = stamp;
        self.photos_sync.error = Some((message.clone(), needs_access));
        if !said {
            self.show_notice(format!("Couldn't follow the Photos library. {message}"), cx);
        }
    }

    /// Bring the catalog up to what a reading of the library found.
    fn take_library_changes(&mut self, stamp: Option<Stamp>, changes: Changes, cx: &mut Context<Self>) {
        let Changes { added, moved, gone, collections } = changes;
        self.photos_sync.read_at = stamp;
        self.photos_sync.last = Some(chrono::Local::now());
        self.photos_sync.error = None;

        // Every version of a photo (its virtual copies have the same original) goes with it.
        let mut now_gone = HashSet::new();
        let mut relocated = Vec::new();
        let from_library: Vec<PhotoId> = self.catalog.photos().iter().filter(|photo| matches!(photo.origin, Origin::ApplePhotos { .. })).map(|photo| photo.id).collect();
        for id in from_library {
            let Origin::ApplePhotos { uuid, path } = &mut self.catalog.photo_mut(id).origin else { continue };
            if gone.contains(uuid.as_str()) {
                now_gone.insert(id);
            } else if let Some(original) = moved.get(uuid.as_str())
                && original != path
            {
                *path = original.clone();
                relocated.push(id);
            }
        }
        let left = now_gone.difference(&self.catalog.gone_from_library).count();
        let back = self.catalog.gone_from_library.difference(&now_gone).count();
        self.catalog.gone_from_library = now_gone;

        let came: Vec<PhotoId> = added.iter().map(|photo| photo.id).collect();
        self.catalog.add_photos(added);
        if !came.is_empty() {
            // What came in is the catalog's latest import.
            self.catalog.next_batch += 1;
        }
        let followed = self.followed_library();
        let albums = self.take_albums(collections, followed.as_deref());
        if came.is_empty() && relocated.is_empty() && left == 0 && back == 0 && !albums {
            return;
        }

        self.dirty.extend(came.iter().chain(&relocated).copied());
        self.catalog_dirty |= albums || !came.is_empty();
        self.save_now(cx);
        if let Source::Collection(id) = &self.source
            && self.catalog.collection(id).is_none()
        {
            self.set_source(Source::All, cx);
        }
        if relocated.contains(&self.selected) {
            self.preview.photo = None;
            self.request_develop(cx);
        }
        // The first photos of an empty catalog: one of them is the one in hand. So is one of
        // what came, where what came is all that is showing now (the latest import).
        let visible = self.visible_photos();
        if (!self.catalog.contains(self.selected) || (!came.is_empty() && !visible.is_empty() && !visible.contains(&self.selected)))
            && let Some(first) = visible.first().copied().or(came.first().copied())
        {
            self.select(first, cx);
        }
        self.missing_changed(cx);
        let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut said = Vec::new();
        if !came.is_empty() {
            said.push(count(came.len(), "new photo", "new photos"));
        }
        if left > 0 {
            said.push(format!("{} no longer there", count(left, "photo is", "photos are")));
        }
        if back > 0 {
            said.push(format!("{} back", count(back, "photo is", "photos are")));
        }
        if !said.is_empty() {
            self.show_notice(format!("Photos library: {}", said.join(", ")), cx);
        }
        cx.notify();
    }

    /// Make the catalog's album collections what `albums` says they are. One the catalog has
    /// keeps the place it was given among the collection sets. With `library`, the one being
    /// followed, a collection whose album the library no longer has goes. Whether anything
    /// changed is returned.
    pub(crate) fn take_albums(&mut self, albums: Vec<Collection>, library: Option<&Path>) -> bool {
        self.catalog.invalidate_queries();
        let mut changed = false;
        if let Some(library) = library {
            let there: HashSet<&str> = albums.iter().map(|album| album.id.as_str()).collect();
            // An album of another library's photos is not this library's to take away.
            let elsewhere = |id: &PhotoId| self.catalog.contains(*id) && !matches!(&self.catalog.photo(*id).origin, Origin::ApplePhotos { path, .. } if path.starts_with(library));
            let dropped: Vec<String> = self
                .catalog
                .collections
                .iter()
                .filter(|collection| collection.id.starts_with(ALBUM) && !there.contains(collection.id.as_str()) && !collection.members.iter().any(elsewhere))
                .map(|collection| collection.id.clone())
                .collect();
            for id in dropped {
                changed |= self.catalog.delete_collection(&id) > 0;
            }
        }
        for album in albums {
            match self.catalog.collections.iter_mut().find(|collection| collection.id == album.id) {
                Some(existing) if existing.name == album.name && existing.members == album.members => {}
                Some(existing) => {
                    (existing.name, existing.members) = (album.name, album.members);
                    changed = true;
                }
                None => {
                    self.catalog.collections.push(album);
                    changed = true;
                }
            }
        }
        changed
    }

    /// The header's way to the Photos library, where a page is how it is reached: choose
    /// it, let the page read it again, or bring the catalog up to it.
    pub fn photos_library_button(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(not(target_family = "wasm"))]
        {
            let _ = cx;
            None
        }
        #[cfg(target_family = "wasm")]
        {
            use gpui_pre::IntoElement;
            use mkit::button::{Button, Size, Variant};
            let following = self.catalog.follows.is_some();
            if !following && !crate::photos_page::can_choose() {
                return None;
            }
            let (label, tip) = match (following, self.photos_sync.asks) {
                (false, _) => ("Photos library…", "Follow a Photos library. Choose the library bundle or the Pictures folder that contains it. Laika reads the library without changing it."),
                (true, true) => ("Reconnect Photos…", "Let this page read the Photos library again"),
                (true, false) => ("Sync Photos", "Bring the catalog up to the Photos library"),
            };
            let reading = self.photos_sync.reading;
            let button = Button::new(label)
                .id(crate::ui::id("header-photos-library"))
                .variant(Variant::Outline)
                .size(Size::Small)
                .disabled(reading)
                .loading(reading)
                .on_click(cx.listener(|this, _, _, cx| this.photos_library_pressed(cx)));
            Some(mkit::tooltip::Tooltip::new(tip, button).id(crate::ui::id("header-photos-library-tip")).into_any_element())
        }
    }

    /// A library was imported by hand. With `follow` the catalog follows it from here on.
    /// Either way, what had been taken out of the catalog came back with the import.
    pub(crate) fn imported_photos_library(&mut self, library: PathBuf, follow: bool, cx: &mut Context<Self>) {
        // By its full path, as the originals inside it are known.
        let library = std::path::absolute(&library).unwrap_or(library).to_string_lossy().into_owned();
        let following = self.catalog.follows.as_ref().is_some_and(|followed| followed.library == library);
        if !follow && !following {
            return;
        }
        self.catalog.follows = Some(Followed { library, left_out: BTreeSet::new() });
        self.catalog_dirty = true;
        self.save_now(cx);
        if !following {
            self.watch_photos_library(cx);
        }
        self.refresh_catalog_panel(cx);
    }

    /// Stop following the library. Its photos stay in the catalog, as they are.
    pub fn stop_following_photos(&mut self, cx: &mut Context<Self>) {
        if self.catalog.follows.take().is_none() {
            return;
        }
        self.catalog.gone_from_library.clear();
        self.photos_sync = PhotosSync::default();
        self.catalog_dirty = true;
        self.save_now(cx);
        self.missing_changed(cx);
        self.refresh_catalog_panel(cx);
        self.show_notice("This catalog no longer follows the Photos library", cx);
        cx.notify();
    }

    /// Photos were taken out of the catalog by hand: those of the followed library are
    /// remembered, so that following it doesn't bring them back. `origins` are the removed
    /// photos', and the catalog no longer has them.
    pub(crate) fn leave_out_of_library(&mut self, origins: &[Origin]) {
        let Some(library) = self.followed_library() else { return };
        // A virtual copy that went leaves its master, and the photo, in the catalog.
        let kept = self.catalog.library_photos();
        let Some(followed) = &mut self.catalog.follows else { return };
        for origin in origins {
            if let Origin::ApplePhotos { uuid, path } = origin
                && path.starts_with(&library)
                && !kept.contains_key(uuid)
            {
                followed.left_out.insert(uuid.clone());
            }
        }
    }
}

/// A page's way to the library: the folder its visitor chose (`photos_page`).
#[cfg(target_family = "wasm")]
impl Laika {
    /// The page opened on a catalog that follows a library: read it, if the browser still
    /// lets the page, and otherwise wait to be asked ([`Self::photos_library_pressed`]).
    fn reopen_library(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let kept = crate::photos_page::kept().await;
            this.update(cx, |this, cx| {
                match kept {
                    crate::photos_page::Kept::Open(name) => this.library_opened(name, cx),
                    // Known but not allowed yet, or forgotten by the browser: either way it
                    // takes a click.
                    crate::photos_page::Kept::Asks(_) | crate::photos_page::Kept::None => {
                        this.photos_sync.asks = true;
                        this.show_notice("This catalog follows a Photos library. Choose Reconnect Photos… to read it again.", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The header's button: choose a library, let the page back into the one it has, or
    /// read it again.
    pub fn photos_library_pressed(&mut self, cx: &mut Context<Self>) {
        use crate::photos_page::{self, Refused};
        if self.photos_sync.reading {
            return;
        }
        let following = self.catalog.follows.is_some();
        if following && !self.photos_sync.asks {
            return self.sync_photos_library(cx);
        }
        cx.spawn(async move |this, cx| {
            // Back into the library chosen before, if the browser still knows it. A browser
            // lets a page ask only shortly after a click, and this is the first thing asked.
            let opened = match following {
                true => match photos_page::allow().await {
                    Err(Refused::NotALibrary) => photos_page::choose().await,
                    answered => answered,
                },
                false => photos_page::choose().await,
            };
            this.update(cx, |this, cx| match opened {
                Ok(name) => this.library_opened(name, cx),
                Err(Refused::Cancelled) => {}
                Err(refused) => this.show_notice(refused.to_string(), cx),
            })
            .ok();
        })
        .detach();
    }

    /// The page can read the library called `name`: the catalog follows it, and is brought
    /// up to it.
    fn library_opened(&mut self, name: String, cx: &mut Context<Self>) {
        let library = crate::photos_page::root(&name).to_string_lossy().into_owned();
        self.photos_sync.asks = false;
        // What couldn't be fetched while the library was out of reach can be now.
        self.photos_sync.unfetched.clear();
        self.photos_sync.unraised.clear();
        self.thumb_failed.clear();
        self.request_develop(cx);
        if self.catalog.follows.as_ref().is_none_or(|followed| followed.library != library) {
            self.catalog.follows = Some(Followed { library, left_out: BTreeSet::new() });
            self.catalog_dirty = true;
            self.save_now(cx);
        }
        self.sync_photos_library(cx);
        cx.notify();
    }

    /// Before a develop of the photo in hand: if it is one of the library's and its pixels
    /// aren't here, they are fetched, and the develop waits for them (true is returned, and
    /// the develop is asked for again when they come). Photos' own preview comes first,
    /// which is quick. In Develop the original follows it, and takes its place.
    pub(crate) fn fetch_before_develop(&mut self, cx: &mut Context<Self>) -> bool {
        use crate::fetched::From;
        let id = self.selected;
        let origin = self.catalog.photo(id).origin.clone();
        let Origin::ApplePhotos { path, .. } = &origin else { return false };
        let sync = &mut self.photos_sync;
        match crate::fetched::from(&origin) {
            Some(From::Original) => return false,
            Some(From::Preview) => {
                if self.module == crate::app::Module::Develop && !sync.unraised.contains(&id) && sync.raising.insert(id) {
                    self.raise_to_original(id, origin.clone(), cx);
                }
                return false;
            }
            None => {}
        }
        if sync.unfetched.contains(&id) {
            return false; // The develop says what is wrong.
        }
        if !sync.fetching.insert(id) {
            return true;
        }
        let path = path.clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let fetched = match crate::photos_page::preview(&path, false).await {
                Some(bytes) => decode(&path.with_extension("jpeg"), &bytes).map(|source| (From::Preview, source)),
                // Photos made no preview of it: the original it is.
                None => original_of(&path).await.map(|source| (From::Original, source)),
            };
            this.update(cx, |this, cx| {
                this.photos_sync.fetching.remove(&id);
                match fetched {
                    Ok((from, source)) => {
                        log::info!("{from:?} of {} here in {:?}", path.display(), started.elapsed());
                        crate::fetched::put(&origin, from, source)
                    }
                    Err(error) => {
                        log::warn!("nothing fetched for {}: {error}", path.display());
                        this.photos_sync.unfetched.insert(id);
                    }
                }
                this.preview.reload = true;
                this.request_develop(cx);
            })
            .ok();
        })
        .detach();
        true
    }

    /// Fetch the original of a photo that is being developed from Photos' preview of it,
    /// and develop it again from that.
    fn raise_to_original(&mut self, id: PhotoId, origin: Origin, cx: &mut Context<Self>) {
        let Origin::ApplePhotos { path, .. } = &origin else { return };
        let path = path.clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let fetched = original_of(&path).await;
            this.update(cx, |this, cx| {
                this.photos_sync.raising.remove(&id);
                match fetched {
                    Ok(source) => {
                        log::info!("the original of {} here in {:?}, {} × {}", path.display(), started.elapsed(), source.width, source.height);
                        crate::fetched::put(&origin, crate::fetched::From::Original, source);
                        if this.selected == id {
                            this.preview.reload = true;
                            this.request_develop(cx);
                        }
                        this.refresh_source_status(cx);
                    }
                    Err(error) => {
                        log::info!("{} stays on Photos' preview: {error}", path.display());
                        this.photos_sync.unraised.insert(id);
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

/// A photo's pixels from a file's bytes, no larger than a smart preview is.
#[cfg(target_family = "wasm")]
fn decode(path: &Path, bytes: &[u8]) -> Result<crate::imaging::SourceImage, String> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    crate::imaging::decode::decode_named(&name, bytes, Some(crate::smart_preview::EDGE)).map(|(source, _)| source)
}

#[cfg(target_family = "wasm")]
async fn original_of(path: &Path) -> Result<crate::imaging::SourceImage, String> {
    decode(path, &crate::photos_page::original(path).await?)
}

/// The pixels a thumbnail of `origin` is made from, where a page has to fetch them: Photos'
/// small picture of it, or its larger one, or failing both the original. `None` for a
/// photo that isn't the library's.
#[cfg(target_family = "wasm")]
pub async fn thumb_source(origin: &Origin) -> Option<Result<crate::imaging::SourceImage, String>> {
    let Origin::ApplePhotos { path, .. } = origin else { return None };
    let bytes = match crate::photos_page::preview(path, true).await {
        Some(bytes) => Ok((path.with_extension("jpeg"), bytes)),
        None => match crate::photos_page::preview(path, false).await {
            Some(bytes) => Ok((path.with_extension("jpeg"), bytes)),
            None => crate::photos_page::original(path).await.map(|bytes| (path.clone(), bytes)),
        },
    };
    Some(bytes.and_then(|(named, bytes)| {
        let name = named.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        crate::imaging::decode::decode_named(&name, &bytes, Some(crate::thumbs::THUMB_EDGE)).map(|(source, _)| source)
    }))
}

/// Have `origin`'s original here for an export of it, if it is the library's and a page has
/// to fetch it. One that can't be had leaves the export to what is here already.
#[cfg(target_family = "wasm")]
pub async fn fetch_original(origin: &Origin) {
    let Origin::ApplePhotos { path, .. } = origin else { return };
    if crate::fetched::from(origin) == Some(crate::fetched::From::Original) {
        return;
    }
    match original_of(path).await {
        Ok(source) => crate::fetched::put(origin, crate::fetched::From::Original, source),
        Err(_) if crate::fetched::from(origin).is_some() => {}
        Err(error) => {
            // Photos' preview of it, then, where the original can't be read (an HEIC).
            if let Some(bytes) = crate::photos_page::preview(path, false).await
                && let Ok(source) = decode(&path.with_extension("jpeg"), &bytes)
            {
                crate::fetched::put(origin, crate::fetched::From::Preview, source);
            } else {
                log::warn!("nothing to export {} from: {error}", path.display());
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::apple_photos::{self, fixture, read_library};

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-photos-sync-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The catalog's side of a comparison, from the photos a reading brought in.
    fn known(photos: &[Photo]) -> HashMap<String, (PhotoId, PathBuf)> {
        photos
            .iter()
            .filter_map(|photo| match &photo.origin {
                Origin::ApplePhotos { uuid, path } => Some((uuid.clone(), (photo.id, path.clone()))),
                _ => None,
            })
            .collect()
    }

    /// Reads the real default Photos library twice, as following it does: once into an empty
    /// catalog, once into the catalog that made. Prints only counts and times.
    #[test]
    #[ignore]
    fn follows_the_real_photos_library() {
        let library = apple_photos::default_library().expect("no Photos library");
        let none = BTreeSet::new();
        let started = std::time::Instant::now();
        let first = compare(&library, read_library(&library).unwrap(), &HashMap::new(), &none, 0, 1);
        let first_took = started.elapsed();
        let catalog = known(&first.added);
        let started = std::time::Instant::now();
        let stamp = apple_photos::stamp(&library);
        let again = compare(&library, read_library(&library).unwrap(), &catalog, &none, first.added.len(), 2);
        println!(
            "first reading: {} photos, {} albums in {first_took:?}; again: {} new, {} gone, {} moved in {:?}; stamp {}",
            first.added.len(),
            first.collections.len(),
            again.added.len(),
            again.gone.len(),
            again.moved.len(),
            started.elapsed(),
            if stamp.is_some() { "seen" } else { "not seen" },
        );
        assert!(again.added.is_empty() && again.gone.is_empty() && again.moved.is_empty(), "a library nothing was done to has nothing new");
    }

    #[test]
    fn a_library_is_followed_through_what_photos_does_to_it() {
        let dir = temp("compare");
        let library = std::path::absolute(fixture::library(&dir)).unwrap();
        let none = BTreeSet::new();

        // The first reading brings in the three photos (not the video) and the album.
        let first = compare(&library, read_library(&library).unwrap(), &HashMap::new(), &none, 10, 1);
        assert_eq!(first.added.iter().map(|photo| photo.id).collect::<Vec<_>>(), [10, 11, 12]);
        assert!(first.gone.is_empty() && first.moved.is_empty());
        assert_eq!(first.collections.len(), 1);
        assert_eq!((first.collections[0].name.as_str(), &first.collections[0].members), ("Trips", &HashSet::from([10, 11])));
        let catalog = known(&first.added);

        // Read again with nothing done in Photos: nothing to do here.
        let again = compare(&library, read_library(&library).unwrap(), &catalog, &none, 13, 2);
        assert!(again.added.is_empty() && again.gone.is_empty() && again.moved.is_empty());
        assert_eq!(again.collections[0].members, HashSet::from([10, 11]));

        // In Photos: a photo is added and put in the album, one is deleted (it goes to
        // Recently Deleted), one's original is filed elsewhere, and the album is renamed.
        fixture::add_photo(&library, 7, "P7");
        std::fs::create_dir_all(library.join("originals/B")).unwrap();
        std::fs::rename(library.join("originals/A/P3.jpg"), library.join("originals/B/P3.jpg")).unwrap();
        fixture::run(
            &library,
            "UPDATE ZASSET SET ZTRASHEDSTATE = 1 WHERE ZUUID = 'P2';
             UPDATE ZASSET SET ZDIRECTORY = 'B' WHERE ZUUID = 'P3';
             UPDATE ZGENERICALBUM SET ZTITLE = 'Journeys' WHERE ZUUID = 'AL-TRIPS';
             INSERT INTO Z_7ASSETS VALUES (53,7,3);",
        );
        let after = compare(&library, read_library(&library).unwrap(), &catalog, &none, 13, 2);
        assert_eq!(after.added.len(), 1);
        assert!(matches!(&after.added[0].origin, Origin::ApplePhotos { uuid, .. } if uuid == "P7") && after.added[0].id == 13);
        assert_eq!(after.gone, HashSet::from(["P2".to_string()]));
        assert_eq!(after.moved, HashMap::from([("P3".to_string(), library.join("originals/B/P3.jpg"))]));
        assert_eq!(after.collections[0].name, "Journeys");
        assert_eq!(after.collections[0].members, HashSet::from([10, 13]), "the deleted photo left the album, the new one is in it");

        // A photo taken out of the catalog by hand stays out, and is not missed either.
        let mut without = catalog.clone();
        without.remove("P1");
        let left_out = BTreeSet::from(["P1".to_string()]);
        let quiet = compare(&library, read_library(&library).unwrap(), &without, &left_out, 13, 2);
        assert!(quiet.added.iter().all(|photo| !matches!(&photo.origin, Origin::ApplePhotos { uuid, .. } if uuid == "P1")));
        assert!(!quiet.gone.contains("P1"));

        // A photo from some other library is not this library's to have lost.
        let mut mixed = catalog.clone();
        mixed.insert("ELSEWHERE".into(), (99, PathBuf::from("/Other.photoslibrary/originals/0/x.jpg")));
        let other = compare(&library, read_library(&library).unwrap(), &mixed, &none, 13, 2);
        assert!(!other.gone.contains("ELSEWHERE"));

        // The stamp tells a changed library from an unchanged one.
        let before = apple_photos::stamp(&library);
        assert!(before.is_some() && before == apple_photos::stamp(&library));
        fixture::add_photo(&library, 8, "P8");
        assert_ne!(before, apple_photos::stamp(&library));
        assert_eq!(apple_photos::stamp(&dir.join("Nowhere.photoslibrary")), None);

        std::fs::remove_dir_all(dir).ok();
    }
}
