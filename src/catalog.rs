//! The photo catalog: photos, their develop settings and edit history, presets and collections.

use crate::smart::Smart;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::imaging::color::temp_offset;
use crate::imaging::{DEFAULT_WHITE, Param, Settings, SourceImage, decode, scene};

pub type PhotoId = usize;

/// Where a photo's pixels come from.
#[derive(Clone)]
pub enum Origin {
    /// A procedural scene from the bundled sample shoot.
    Sample(usize),
    /// A file imported from disk, referenced where it is.
    File { path: PathBuf },
    /// An original inside an Apple Photos library, referenced in place and never written.
    ApplePhotos { uuid: String, path: PathBuf },
}

impl Origin {
    /// A stable key for caches derived from this photo's pixels.
    pub fn cache_key(&self) -> String {
        match self {
            Origin::Sample(i) => format!("sample-{i}"),
            Origin::ApplePhotos { uuid, .. } => format!("apple-{uuid}"),
            Origin::File { path } => {
                let modified = std::fs::metadata(path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                let hash = path.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                    (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
                });
                format!("file-{hash:016x}-{modified}")
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct Exif {
    pub iso: String,
    pub focal: String,
    pub aperture: String,
    pub shutter: String,
    pub lens: String,
    pub dimensions: String,
    /// Make and model, e.g. "NIKON CORPORATION NIKON D800".
    pub camera: String,
    /// Latitude and longitude in degrees, from GPS.
    pub location: Option<(f64, f64)>,
}

/// A named copy of a photo's develop settings, kept until it's deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub name: String,
    pub settings: Settings,
}

#[derive(Clone)]
pub struct HistoryEntry {
    /// Consecutive edits with the same key collapse into one entry, as a drag would.
    pub key: String,
    pub label: String,
    pub value: String,
    pub settings: Settings,
}

/// Lightroom's three-state flag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flag {
    #[default]
    Unflagged,
    Picked,
    Rejected,
}

/// The five label colours. A photo's label is text (as in XMP and Lightroom); its colour is the
/// position of that text in the catalog's label names.
pub const LABEL_COLORS: [(&str, u32); 5] =
    [("Red", 0xe5484d), ("Yellow", 0xf5c542), ("Green", 0x46a758), ("Blue", 0x3e8eed), ("Purple", 0x9b5de5)];

pub fn default_label_names() -> [String; 5] {
    LABEL_COLORS.map(|(name, _)| name.to_string())
}

#[derive(Clone)]
pub struct Photo {
    pub id: PhotoId,
    pub name: String,
    pub folder: String,
    pub captured: String,
    /// Capture time in seconds since the Unix epoch, for sorting.
    pub captured_at: i64,
    pub exif: Exif,
    pub origin: Origin,
    pub settings: Settings,
    pub rating: u8,
    pub flag: Flag,
    /// The colour label's name ("Red", or whatever the catalog calls it); empty for none.
    pub label: String,
    pub quick_collection: bool,
    pub keywords: Vec<String>,
    pub title: String,
    pub caption: String,
    /// Newest first. `history_cursor` is the state the photo currently shows.
    pub history: Vec<HistoryEntry>,
    pub history_cursor: usize,
    /// Sorted by name, as Lightroom lists them.
    pub snapshots: Vec<Snapshot>,
    pub import_batch: usize,
    /// Size of the original in bytes, when known (for duplicate checks).
    pub file_size: Option<u64>,
    /// SHA-256 of the original, recorded when Laika imported or copied the file.
    pub content_hash: Option<String>,
    /// The camera's As-shot white balance (Kelvin, tint), for RAW files. Temp and Tint are
    /// offsets from it; without one they are relative, as for JPEGs.
    pub as_shot: Option<(f32, f32)>,
    /// How the catalog's metadata relates to the file's XMP.
    pub xmp: crate::metadata::Sync,
    /// For a virtual copy, the photo whose file it shares. Its settings and metadata are its
    /// own and live in the catalog only.
    pub copy_of: Option<PhotoId>,
    /// A virtual copy's name ("Copy 1"); empty for a master.
    pub copy_name: String,
    /// When the photo was last changed in Develop (seconds since 1970); `None` if never.
    pub edited_at: Option<i64>,
    /// For a proof copy, the output it is being prepared for.
    pub proof: Option<ProofSetup>,
}

/// What a photo is soft proofed against: an output profile and how to render into it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProofSetup {
    /// The profile's own name (its description), which is what the person chose.
    pub profile: String,
    /// The profile's file.
    pub path: PathBuf,
    pub intent: crate::imaging::proof::Intent,
    /// Show the paper's white and the ink's black, not the display's.
    pub simulate: bool,
}

impl ProofSetup {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "profile": self.profile,
            "path": self.path.to_string_lossy(),
            "intent": self.intent.id(),
            "simulate": self.simulate,
        })
    }

    pub fn from_json(stored: &serde_json::Value) -> Option<ProofSetup> {
        let text = |key: &str| stored.get(key).and_then(serde_json::Value::as_str);
        Some(ProofSetup {
            profile: text("profile").filter(|name| !name.is_empty())?.to_string(),
            path: PathBuf::from(text("path")?),
            intent: text("intent").and_then(crate::imaging::proof::Intent::from_id).unwrap_or_default(),
            simulate: stored.get("simulate").and_then(serde_json::Value::as_bool).unwrap_or(false),
        })
    }
}

impl Photo {
    pub fn is_virtual_copy(&self) -> bool {
        self.copy_of.is_some()
    }

    /// The master of this photo's file: itself, unless it's a virtual copy.
    pub fn master_id(&self) -> PhotoId {
        self.copy_of.unwrap_or(self.id)
    }

    /// Width over height of the original (from its recorded dimensions).
    pub fn photo_aspect(&self) -> f32 {
        let mut parts = self.exif.dimensions.split('×').map(|p| p.trim().parse::<f32>().ok());
        match (parts.next().flatten(), parts.next().flatten()) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => w / h,
            _ => 1.5,
        }
    }

    /// Width over height as the photo shows, after its crop.
    pub fn display_aspect(&self) -> f32 {
        self.settings.crop.aspect(self.photo_aspect(), 1.0)
    }

    pub fn picked(&self) -> bool {
        self.flag == Flag::Picked
    }

    pub fn rejected(&self) -> bool {
        self.flag == Flag::Rejected
    }

    pub fn is_edited(&self) -> bool {
        !self.settings.is_default()
    }

    /// Record an edit. Editing from an earlier history state discards the states after it.
    pub fn record(&mut self, key: impl Into<String>, label: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        self.history.drain(..self.history_cursor);
        self.history_cursor = 0;
        self.edited_at = Some(chrono::Utc::now().timestamp());
        let entry =
            HistoryEntry { key: key.clone(), label: label.into(), value: value.into(), settings: self.settings };
        match self.history.first_mut() {
            Some(top) if top.key == key => *top = entry,
            _ => self.history.insert(0, entry),
        }
    }

    /// Forget every step but the state the photo is in, which becomes the only one (so there
    /// is still something to undo back to). The photo's settings don't change.
    pub fn clear_history(&mut self, when: impl Into<String>) {
        self.history = vec![HistoryEntry {
            key: "cleared".into(),
            label: "History cleared".into(),
            value: when.into(),
            settings: self.settings,
        }];
        self.history_cursor = 0;
    }

    /// Forget the steps newer than `index`, making it the newest. The photo moves to that
    /// step if it was on one of those forgotten.
    pub fn clear_history_above(&mut self, index: usize) {
        if index == 0 || index >= self.history.len() {
            return;
        }
        self.history.drain(..index);
        match self.history_cursor.checked_sub(index) {
            Some(cursor) => self.history_cursor = cursor,
            None => {
                self.history_cursor = 0;
                self.settings = self.history[0].settings;
            }
        }
    }

    /// Save `settings` as a snapshot called `name`; returns where it sits in the list.
    pub fn add_snapshot(&mut self, name: impl Into<String>, settings: Settings) -> usize {
        let name = name.into();
        // After any others of the same name, so the newest of a name is last.
        let key = name.to_lowercase();
        let index = self.snapshots.partition_point(|s| s.name.to_lowercase() <= key);
        self.snapshots.insert(index, Snapshot { name, settings });
        index
    }

    /// Rename a snapshot, which may move it; returns its new place.
    pub fn rename_snapshot(&mut self, index: usize, name: impl Into<String>) -> Option<usize> {
        if index >= self.snapshots.len() {
            return None;
        }
        let snapshot = self.snapshots.remove(index);
        Some(self.add_snapshot(name, snapshot.settings))
    }

    /// Replace a snapshot's settings with the photo's current ones.
    pub fn update_snapshot(&mut self, index: usize) {
        let settings = self.settings;
        if let Some(snapshot) = self.snapshots.get_mut(index) {
            snapshot.settings = settings;
        }
    }

    pub fn remove_snapshot(&mut self, index: usize) -> Option<Snapshot> {
        (index < self.snapshots.len()).then(|| self.snapshots.remove(index))
    }

    /// Put the photo in a snapshot's state, as a new history step.
    pub fn apply_snapshot(&mut self, index: usize) {
        let Some(snapshot) = self.snapshots.get(index).cloned() else { return };
        self.settings = snapshot.settings;
        let key = format!("snapshot-{}", self.history.len());
        self.record(key, format!("Snapshot: {}", snapshot.name), "");
    }

    pub fn set_param(&mut self, param: Param, value: f32) {
        self.settings.set(param, value);
        let v = self.settings.get(param);
        self.record(format!("{param:?}"), param.history_label(), self.format(param, v));
    }

    /// The light this photo's pixels are balanced for.
    pub fn white(&self) -> (f32, f32) {
        self.as_shot.unwrap_or(DEFAULT_WHITE)
    }

    /// A slider value as this photo shows it (Kelvin for RAW).
    pub fn format(&self, param: Param, value: f32) -> String {
        param.format_for(value, self.as_shot)
    }

    /// Which white balance choice the current Temp and Tint correspond to.
    pub fn white_balance_id(&self) -> &'static str {
        white_balance_id(self.as_shot, &self.settings)
    }

    /// Apply a white balance choice ("as-shot" or a preset id). Presets are absolute colour
    /// temperatures, so they need the photo's As-shot white. Returns the label to record.
    pub fn apply_white_balance(&mut self, id: &str) -> Option<&'static str> {
        if id == "as-shot" {
            self.settings.set(Param::Temp, 0.0);
            self.settings.set(Param::Tint, 0.0);
            return Some("As shot");
        }
        let (kelvin, as_tint) = self.as_shot?;
        let choice = WHITE_BALANCE.iter().find(|wb| wb.0 == id)?;
        self.settings.set(Param::Temp, temp_offset(kelvin, choice.2));
        self.settings.set(Param::Tint, choice.3 - as_tint);
        Some(choice.1)
    }

    /// Jump to history state `index` (0 is newest).
    pub fn revert_to(&mut self, index: usize) {
        if let Some(entry) = self.history.get(index) {
            self.settings = entry.settings;
            self.history_cursor = index;
            self.edited_at = Some(chrono::Utc::now().timestamp());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PresetGroup {
    Color,
    BlackAndWhite,
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub group: PresetGroup,
    pub values: &'static [(Param, f32)],
}

impl Preset {
    pub fn settings(&self) -> Settings {
        let mut s = Settings::default().with(self.values);
        s.bw = self.group == PresetGroup::BlackAndWhite;
        s
    }
}

pub static PRESETS: [Preset; 6] = [
    Preset {
        id: "warm",
        name: "Warm evening",
        group: PresetGroup::Color,
        values: &[
            (Param::Temp, 28.0),
            (Param::Tint, 6.0),
            (Param::Exposure, 0.15),
            (Param::Contrast, 12.0),
            (Param::Highlights, -30.0),
            (Param::Shadows, 22.0),
            (Param::Vibrance, 18.0),
            (Param::Saturation, 4.0),
            (Param::Vignette, -18.0),
        ],
    },
    Preset {
        id: "cool",
        name: "Cool morning",
        group: PresetGroup::Color,
        values: &[
            (Param::Temp, -32.0),
            (Param::Tint, -4.0),
            (Param::Exposure, 0.3),
            (Param::Contrast, -6.0),
            (Param::Highlights, -12.0),
            (Param::Shadows, 18.0),
            (Param::Dehaze, 8.0),
            (Param::Vibrance, 10.0),
        ],
    },
    Preset {
        id: "punchy",
        name: "Punchy",
        group: PresetGroup::Color,
        values: &[
            (Param::Contrast, 35.0),
            (Param::Clarity, 25.0),
            (Param::Dehaze, 15.0),
            (Param::Vibrance, 30.0),
            (Param::Saturation, 10.0),
            (Param::Blacks, -15.0),
            (Param::Whites, 12.0),
        ],
    },
    Preset {
        id: "matte",
        name: "Soft matte",
        group: PresetGroup::Color,
        values: &[
            (Param::Contrast, -25.0),
            (Param::Blacks, 30.0),
            (Param::Highlights, -20.0),
            (Param::Saturation, -15.0),
            (Param::Clarity, -10.0),
            (Param::Dehaze, -15.0),
        ],
    },
    Preset {
        id: "bwhc",
        name: "High contrast",
        group: PresetGroup::BlackAndWhite,
        values: &[
            (Param::Contrast, 45.0),
            (Param::Clarity, 20.0),
            (Param::Whites, 20.0),
            (Param::Blacks, -25.0),
            (Param::Vignette, -25.0),
        ],
    },
    Preset {
        id: "bwsoft",
        name: "Soft",
        group: PresetGroup::BlackAndWhite,
        values: &[
            (Param::Contrast, -10.0),
            (Param::Highlights, -25.0),
            (Param::Shadows, 25.0),
            (Param::Blacks, 15.0),
        ],
    },
];

/// White balance presets for RAW: (id, label, Kelvin, tint), absolute as in Lightroom.
/// Which white balance choice `settings` correspond to, for a photo with this As-shot white.
pub fn white_balance_id(as_shot: Option<(f32, f32)>, settings: &Settings) -> &'static str {
    let (temp, tint) = (settings.get(Param::Temp), settings.get(Param::Tint));
    if temp == 0.0 && tint == 0.0 {
        return "as-shot";
    }
    let Some((kelvin, as_tint)) = as_shot else { return "custom" };
    WHITE_BALANCE
        .iter()
        .find(|wb| (temp - temp_offset(kelvin, wb.2)).abs() < 0.6 && (tint - (wb.3 - as_tint)).abs() < 0.6)
        .map_or("custom", |wb| wb.0)
}

pub static WHITE_BALANCE: [(&str, &str, f32, f32); 6] = [
    ("daylight", "Daylight", 5500.0, 10.0),
    ("cloudy", "Cloudy", 6500.0, 10.0),
    ("shade", "Shade", 7500.0, 10.0),
    ("tungsten", "Tungsten", 2850.0, 0.0),
    ("fluorescent", "Fluorescent", 3800.0, 21.0),
    ("flash", "Flash", 5500.0, 0.0),
];

/// The white the procedural sample scenes are treated as shot under, so they behave like RAW.
pub const SAMPLE_WHITE: (f32, f32) = (5450.0, 0.0);

/// Library sources in the left panel.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    All,
    QuickCollection,
    PreviousImport,
    /// A folder: a directory on disk by its full path, or (for photos with no directory, such
    /// as the sample shoot) by its name.
    Folder(String),
    Collection(String),
    /// The photos whose files weren't on disk when last looked for, and those the Photos
    /// library this catalog follows no longer has.
    Missing,
}

/// The Apple Photos library a catalog follows: what the library gains, loses and files into
/// albums, the catalog does too (see `photos_sync`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Followed {
    /// The library's bundle, by its full path.
    pub library: String,
    /// Photos taken out of this catalog by hand, by the library's id for them. The library
    /// still has them, and following it doesn't bring them back.
    pub left_out: std::collections::BTreeSet<String>,
}

/// A collection of photos: one photos are put into by hand, a smart one (whatever meets its
/// rules), or a set, which holds other collections and no photos of its own.
#[derive(Clone, Debug)]
pub struct Collection {
    pub id: String,
    pub name: String,
    /// Where it came from, shown as a group in the Collections panel (e.g. "Apple Photos").
    pub group: Option<String>,
    /// The collection set this one is in.
    pub parent: Option<String>,
    /// A collection set.
    pub set: bool,
    pub smart: Option<Smart>,
    pub members: HashSet<PhotoId>,
}

impl Collection {
    pub fn manual(id: impl Into<String>, name: impl Into<String>, members: impl IntoIterator<Item = PhotoId>) -> Self {
        Self { id: id.into(), name: name.into(), group: None, parent: None, set: false, smart: None, members: members.into_iter().collect() }
    }

    /// Photos can be put into it by hand: it is neither a set nor a smart collection.
    pub fn takes_photos(&self) -> bool {
        !self.set && self.smart.is_none()
    }

    /// Whether `photo` is in it at the time `now`. A set has no photos of its own.
    fn holds(&self, photo: &Photo, now: i64, label_names: &[String; 5]) -> bool {
        match &self.smart {
            Some(smart) => smart.matches(photo, now, label_names),
            None => !self.set && self.members.contains(&photo.id),
        }
    }
}

pub struct Catalog {
    pub name: String,
    photos: Vec<Photo>,
    index: HashMap<PhotoId, usize>,
    pub collections: Vec<Collection>,
    pub next_batch: usize,
    /// What this catalog calls the red, yellow, green, blue and purple labels.
    pub label_names: [String; 5],
    /// The collection B adds to and removes from; `None` is the Quick collection.
    pub target: Option<String>,
    /// Folders the Folders panel lists even with no photos of their own: a parent folder it
    /// was asked to show, or one made from the panel. Full paths.
    pub shown_folders: std::collections::BTreeSet<String>,
    /// A folder shows the photos in the folders under it too (Lightroom's "Show Photos in
    /// Subfolders").
    pub subfolders: bool,
    /// Photos whose files weren't on disk when last looked for. Not stored: it is found
    /// again each time the catalog opens.
    pub missing: HashSet<PhotoId>,
    /// The Photos library this catalog follows, if it follows one.
    pub follows: Option<Followed>,
    /// Photos the followed library no longer has (deleted there, or in its Recently Deleted).
    /// They count as missing. Not stored: each look at the library finds it again.
    pub gone_from_library: HashSet<PhotoId>,
}

impl Catalog {
    pub fn new(name: impl Into<String>, photos: Vec<Photo>, collections: Vec<Collection>, next_batch: usize) -> Self {
        let mut catalog = Self {
            name: name.into(),
            photos,
            index: HashMap::new(),
            collections,
            next_batch,
            label_names: default_label_names(),
            target: None,
            shown_folders: Default::default(),
            subfolders: true,
            missing: HashSet::new(),
            follows: None,
            gone_from_library: HashSet::new(),
        };
        catalog.reindex();
        catalog
    }

    /// Which of the five colours a label shows as. Text that isn't one of this catalog's names
    /// (a label from another app's set) has no colour.
    pub fn label_index(&self, label: &str) -> Option<usize> {
        if label.is_empty() {
            return None;
        }
        self.label_names.iter().position(|name| name.eq_ignore_ascii_case(label))
    }

    /// Rename a label colour. Photos carrying the old name follow; their ids are returned so
    /// they can be saved.
    pub fn rename_label(&mut self, index: usize, name: &str) -> Vec<PhotoId> {
        let name = name.trim();
        let taken = self.label_names.iter().enumerate().any(|(i, n)| i != index && n.eq_ignore_ascii_case(name));
        if name.is_empty() || taken || self.label_names[index] == name {
            return Vec::new();
        }
        let old = std::mem::replace(&mut self.label_names[index], name.to_string());
        let mut changed = Vec::new();
        for photo in &mut self.photos {
            if photo.label.eq_ignore_ascii_case(&old) {
                photo.label = name.to_string();
                changed.push(photo.id);
            }
        }
        changed
    }

    /// Take photos out of the catalog and out of every collection. When a master goes and
    /// virtual copies of it stay, the first of them becomes the master. Returns the photos
    /// that changed that way, so they can be saved.
    pub fn remove_photos(&mut self, ids: &HashSet<PhotoId>) -> Vec<PhotoId> {
        self.photos.retain(|p| !ids.contains(&p.id));
        self.gone_from_library.retain(|id| !ids.contains(id));
        for collection in &mut self.collections {
            collection.members.retain(|id| !ids.contains(id));
        }
        self.reindex();
        let orphaned: Vec<PhotoId> =
            self.photos.iter().filter(|p| p.copy_of.is_some_and(|m| ids.contains(&m))).map(|p| p.id).collect();
        let mut heirs: HashMap<PhotoId, PhotoId> = HashMap::new();
        for &id in &orphaned {
            let old = self.photo(id).copy_of.expect("a copy");
            let heir = *heirs.entry(old).or_insert(id);
            let photo = self.photo_mut(id);
            if heir == id {
                photo.copy_of = None;
                photo.copy_name.clear();
            } else {
                photo.copy_of = Some(heir);
            }
        }
        orphaned
    }

    /// For each master that has virtual copies, the smallest id among its versions: a place
    /// in id order that stays put whichever version is the master.
    pub fn families(&self) -> HashMap<PhotoId, PhotoId> {
        let mut families: HashMap<PhotoId, PhotoId> = HashMap::new();
        for photo in self.photos.iter().filter(|p| p.copy_of.is_some()) {
            let master = photo.master_id();
            let first = families.entry(master).or_insert(master);
            *first = (*first).min(photo.id);
        }
        families
    }

    /// The virtual copies of a master, oldest first.
    pub fn copies_of(&self, master: PhotoId) -> Vec<PhotoId> {
        let mut copies: Vec<PhotoId> = self.photos.iter().filter(|p| p.copy_of == Some(master)).map(|p| p.id).collect();
        copies.sort_unstable();
        copies
    }

    /// Every photo over the same file as `id`: the master and its virtual copies.
    pub fn versions_of(&self, id: PhotoId) -> Vec<PhotoId> {
        let master = self.photo(id).master_id();
        let mut all = vec![master];
        all.extend(self.copies_of(master));
        all
    }

    fn next_copy_name(&self, master: PhotoId) -> String {
        let taken: HashSet<&str> = self.photos.iter().filter(|p| p.copy_of == Some(master)).map(|p| p.copy_name.as_str()).collect();
        (1..).map(|n| format!("Copy {n}")).find(|name| !taken.contains(name.as_str())).expect("a free name")
    }

    /// Make a virtual copy of `id`: a new photo over the same file, starting from the same
    /// settings, metadata, history and snapshots. A copy of a copy belongs to the same master.
    pub fn virtual_copy(&mut self, id: PhotoId) -> PhotoId {
        let source = self.photo(id);
        let master = source.master_id();
        let mut copy = source.clone();
        copy.id = self.next_id();
        copy.copy_of = Some(master);
        copy.copy_name = self.next_copy_name(master);
        copy.quick_collection = false;
        // A copy's metadata never goes to the file, so it has no XMP state.
        copy.xmp = crate::metadata::Sync::default();
        let key = format!("virtual-copy-{}", copy.history.len());
        copy.record(key, "Create virtual copy", copy.copy_name.clone());
        let new = copy.id;
        self.add_photos([copy]);
        new
    }

    /// Add the file `path`, made from photo `of` for an external editor, as a photo of its
    /// own. It takes the original's capture time (so it sorts beside it), camera details,
    /// rating, flag, label, keywords, title and caption, and joins the collections the
    /// original is in. Its adjustments start afresh: the original's are in its pixels.
    pub fn add_edit(&mut self, of: PhotoId, path: &Path, dimensions: Option<String>, file_size: Option<u64>, editor: &str) -> PhotoId {
        let mut photo = self.photo(of).clone();
        photo.id = self.next_id();
        photo.name = path.file_name().map_or_else(|| "Untitled".into(), |n| n.to_string_lossy().into_owned());
        photo.folder = path.parent().and_then(|p| p.file_name()).map_or_else(|| "Imported".into(), |n| n.to_string_lossy().into_owned());
        photo.origin = Origin::File { path: path.to_path_buf() };
        if let Some(dimensions) = dimensions {
            photo.exif.dimensions = dimensions;
        }
        photo.settings = Settings::default();
        photo.history =
            vec![HistoryEntry { key: "external-edit".into(), label: "Edit copy".into(), value: editor.into(), settings: Settings::default() }];
        photo.history_cursor = 0;
        photo.snapshots = Vec::new();
        (photo.copy_of, photo.copy_name, photo.proof) = (None, String::new(), None);
        photo.quick_collection = false;
        (photo.file_size, photo.content_hash) = (file_size, None);
        // A TIFF or a JPEG has no As-shot white to be relative to.
        photo.as_shot = None;
        photo.edited_at = None;
        photo.xmp = crate::metadata::Sync::default();
        let id = photo.id;
        self.add_photos([photo]);
        for collection in &mut self.collections {
            if collection.takes_photos() && collection.members.contains(&of) {
                collection.members.insert(id);
            }
        }
        id
    }

    /// A virtual copy made for one output. It carries the proof setup, and is named after the
    /// profile (as Lightroom names a proof copy), so a photo's versions say which print each
    /// one is for. The edits that bring it back into gamut are then its own.
    pub fn proof_copy(&mut self, id: PhotoId, setup: ProofSetup) -> PhotoId {
        let copy = self.virtual_copy(id);
        let master = self.photo(copy).master_id();
        let taken: HashSet<&str> =
            self.photos.iter().filter(|p| p.copy_of == Some(master) && p.id != copy).map(|p| p.copy_name.as_str()).collect();
        let name = std::iter::once(setup.profile.clone())
            .chain((2..).map(|n| format!("{} {n}", setup.profile)))
            .find(|name| !taken.contains(name.as_str()))
            .expect("a free name");
        let photo = self.photo_mut(copy);
        // In place of the step `virtual_copy` recorded.
        if let Some(step) = photo.history.first_mut() {
            step.label = "Proof copy".into();
            step.value = name.clone();
        }
        photo.copy_name = name;
        photo.proof = Some(setup);
        copy
    }

    /// Swap a virtual copy with its master: the copy becomes the master (the version whose
    /// metadata goes to the file) and the old master becomes a copy. Returns every photo that
    /// changed.
    pub fn set_copy_as_master(&mut self, id: PhotoId) -> Vec<PhotoId> {
        let Some(old) = self.photo(id).copy_of else { return Vec::new() };
        let name = std::mem::take(&mut self.photo_mut(id).copy_name);
        let mut changed = self.versions_of(id);
        changed.retain(|v| *v != id && *v != old);
        for &other in &changed {
            self.photo_mut(other).copy_of = Some(id);
        }
        // The old master takes over the copy's name and place.
        let demoted = self.photo_mut(old);
        demoted.copy_of = Some(id);
        demoted.copy_name = name;
        demoted.xmp = crate::metadata::Sync::default();
        self.photo_mut(id).copy_of = None;
        changed.extend([id, old]);
        changed
    }

    fn reindex(&mut self) {
        self.index = self.photos.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
    }

    pub fn photos(&self) -> &[Photo] {
        &self.photos
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.photos.len()
    }

    pub fn contains(&self, id: PhotoId) -> bool {
        self.index.contains_key(&id)
    }

    pub fn photo(&self, id: PhotoId) -> &Photo {
        &self.photos[self.index[&id]]
    }

    pub fn photo_mut(&mut self, id: PhotoId) -> &mut Photo {
        let i = self.index[&id];
        &mut self.photos[i]
    }

    pub fn add_photos(&mut self, photos: impl IntoIterator<Item = Photo>) {
        for photo in photos {
            self.index.insert(photo.id, self.photos.len());
            self.photos.push(photo);
        }
    }

    /// A membership test for `source`, resolved once so it is cheap per photo.
    pub fn matcher<'a>(&'a self, source: &'a Source) -> Box<dyn Fn(&Photo) -> bool + 'a> {
        match source {
            Source::All => Box::new(|_| true),
            Source::QuickCollection => Box::new(|p| p.quick_collection),
            Source::PreviousImport => {
                let batch = self.next_batch.saturating_sub(1);
                Box::new(move |p| p.import_batch == batch)
            }
            Source::Folder(name) if name.starts_with('/') => {
                let (dir, subfolders) = (std::path::Path::new(name), self.subfolders);
                Box::new(move |p| crate::folders::dir_of(p).is_some_and(|d| d == dir || (subfolders && d.starts_with(dir))))
            }
            Source::Folder(name) => Box::new(move |p| p.folder == *name && crate::folders::dir_of(p).is_none()),
            Source::Missing => Box::new(move |p| self.is_missing(p.id)),
            // A collection, or for a set everything in the collections under it. Smart ones
            // are asked each time, so they follow the photos (and the clock).
            Source::Collection(id) => {
                let now = chrono::Utc::now().timestamp();
                let within: Vec<&Collection> = self.collections_within(id);
                Box::new(move |p| within.iter().any(|c| c.holds(p, now, &self.label_names)))
            }
        }
    }

    pub fn count(&self, source: &Source) -> usize {
        let matches = self.matcher(source);
        self.photos.iter().filter(|p| matches(p)).count()
    }

    pub fn source_name(&self, source: &Source) -> String {
        match source {
            Source::All => "All photographs".into(),
            Source::QuickCollection => "Quick collection".into(),
            Source::PreviousImport => "Previous import".into(),
            Source::Folder(name) if name.starts_with('/') => {
                std::path::Path::new(name).file_name().map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned())
            }
            Source::Folder(name) => name.clone(),
            Source::Missing => "Missing photos".into(),
            Source::Collection(id) => self
                .collections
                .iter()
                .find(|c| c.id == *id)
                .map_or_else(|| id.clone(), |c| c.name.clone()),
        }
    }

    /// The collection `id` itself, or for a set every collection under it at any depth.
    fn collections_within(&self, id: &str) -> Vec<&Collection> {
        let Some(top) = self.collection(id) else { return Vec::new() };
        if !top.set {
            return vec![top];
        }
        let mut found = Vec::new();
        let mut sets = vec![id.to_string()];
        while let Some(set) = sets.pop() {
            for c in self.collections.iter().filter(|c| c.parent.as_deref() == Some(set.as_str())) {
                if c.set {
                    // A set can't be inside itself, but a damaged catalog mustn't loop.
                    if c.id != id && !sets.contains(&c.id) {
                        sets.push(c.id.clone());
                    }
                } else {
                    found.push(c);
                }
            }
        }
        found
    }

    pub fn collection(&self, id: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    /// A name no other collection beside it (in the same set) has: `name`, or `name 2`…
    fn free_name(&self, name: &str, parent: Option<&str>, except: Option<&str>) -> String {
        let name = if name.trim().is_empty() { "Untitled" } else { name.trim() };
        let taken = |candidate: &str| {
            self.collections.iter().any(|c| c.parent.as_deref() == parent && Some(c.id.as_str()) != except && c.name.eq_ignore_ascii_case(candidate))
        };
        if !taken(name) {
            return name.to_string();
        }
        (2..).map(|n| format!("{name} {n}")).find(|candidate| !taken(candidate)).expect("some number is free")
    }

    /// Make a collection (`smart` for a smart one), a set when `set`, inside the set `parent`
    /// if that is one. Its id is returned.
    pub fn create_collection(&mut self, name: &str, parent: Option<&str>, set: bool, smart: Option<Smart>) -> String {
        let parent = parent.filter(|id| self.collection(id).is_some_and(|c| c.set)).map(str::to_string);
        let number = self.collections.iter().filter_map(|c| c.id.strip_prefix("user:")?.parse::<u64>().ok()).max().map_or(1, |n| n + 1);
        let id = format!("user:{number}");
        let name = self.free_name(name, parent.as_deref(), None);
        self.collections.push(Collection { parent, set, smart: smart.filter(|_| !set), ..Collection::manual(id.clone(), name, []) });
        id
    }

    /// Rename a collection. The name it ends up with is returned (another beside it may have
    /// had the one asked for), or `None` if there is no such collection.
    pub fn rename_collection(&mut self, id: &str, name: &str) -> Option<String> {
        let parent = self.collection(id)?.parent.clone();
        let name = self.free_name(name, parent.as_deref(), Some(id));
        self.collections.iter_mut().find(|c| c.id == id)?.name = name.clone();
        Some(name)
    }

    /// Delete a collection; a set goes with everything in it. The photos stay in the catalog.
    /// How many collections went is returned.
    pub fn delete_collection(&mut self, id: &str) -> usize {
        let mut going = vec![id.to_string()];
        let mut at = 0;
        while at < going.len() {
            let set = going[at].clone();
            for c in &self.collections {
                if c.parent.as_deref() == Some(set.as_str()) && !going.contains(&c.id) {
                    going.push(c.id.clone());
                }
            }
            at += 1;
        }
        let before = self.collections.len();
        self.collections.retain(|c| !going.contains(&c.id));
        if self.target.as_ref().is_some_and(|t| going.contains(t)) {
            self.target = None;
        }
        before - self.collections.len()
    }

    /// Put a collection into a set, or with `None` back at the top. A set can't go into
    /// itself or into a set inside it. Whether it moved is returned.
    pub fn move_collection(&mut self, id: &str, parent: Option<&str>) -> bool {
        if let Some(parent) = parent {
            if !self.collection(parent).is_some_and(|c| c.set) {
                return false;
            }
            // Walk up from the new parent: meeting the collection itself would be a loop.
            let mut up = Some(parent.to_string());
            while let Some(at) = up {
                if at == id {
                    return false;
                }
                up = self.collection(&at).and_then(|c| c.parent.clone());
            }
        }
        if self.collection(id).is_none_or(|c| c.parent.as_deref() == parent) {
            return false;
        }
        let name = self.collection(id).map(|c| c.name.clone()).unwrap_or_default();
        let name = self.free_name(&name, parent, Some(id));
        let collection = self.collections.iter_mut().find(|c| c.id == id).expect("checked above");
        collection.parent = parent.map(str::to_string);
        collection.name = name;
        true
    }

    /// Put photos into a collection that takes them. How many weren't in it already.
    pub fn add_to_collection(&mut self, id: &str, photos: &[PhotoId]) -> usize {
        let Some(collection) = self.collections.iter_mut().find(|c| c.id == id && c.takes_photos()) else { return 0 };
        photos.iter().filter(|&&photo| collection.members.insert(photo)).count()
    }

    /// Take photos out of a collection. How many were in it.
    pub fn remove_from_collection(&mut self, id: &str, photos: &[PhotoId]) -> usize {
        let Some(collection) = self.collections.iter_mut().find(|c| c.id == id && c.takes_photos()) else { return 0 };
        photos.iter().filter(|&&photo| collection.members.remove(&photo)).count()
    }

    /// The collection B works on, if one is set and it still takes photos.
    pub fn target_collection(&self) -> Option<&Collection> {
        self.target.as_deref().and_then(|id| self.collection(id)).filter(|c| c.takes_photos())
    }

    /// The collections directly inside `parent` (the top level for `None`), as the panel lists
    /// them: sets first, then by name.
    pub fn collections_in(&self, parent: Option<&str>, group: &Option<String>) -> Vec<&Collection> {
        let mut inside: Vec<&Collection> = self.collections.iter().filter(|c| c.parent.as_deref() == parent && (parent.is_some() || c.group == *group)).collect();
        inside.sort_by(|a, b| b.set.cmp(&a.set).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        inside
    }

    /// Whether the photo's file wasn't on disk when last looked for, or the Photos library
    /// this catalog follows no longer has the photo.
    pub fn is_missing(&self, id: PhotoId) -> bool {
        self.missing.contains(&id) || self.gone_from_library.contains(&id)
    }

    pub fn any_missing(&self) -> bool {
        !self.missing.is_empty() || !self.gone_from_library.is_empty()
    }

    /// The photos that came from a Photos library, by the library's id for each. A virtual
    /// copy shares its master's, and it is the master that is named.
    pub fn library_photos(&self) -> HashMap<String, PhotoId> {
        let mut found = HashMap::new();
        for photo in &self.photos {
            if let Origin::ApplePhotos { uuid, .. } = &photo.origin
                && (photo.copy_of.is_none() || !found.contains_key(uuid))
            {
                found.insert(uuid.clone(), photo.id);
            }
        }
        found
    }

    pub fn next_id(&self) -> PhotoId {
        self.photos.iter().map(|p| p.id + 1).max().unwrap_or(0)
    }

    /// The bundled sample shoot: the twenty frames from the design's Library view.
    pub fn sample() -> Self {
        const RATINGS: [u8; 20] = [3, 4, 0, 5, 2, 0, 3, 1, 0, 4, 2, 0, 5, 3, 0, 1, 4, 0, 2, 3];
        const PICKED: [u8; 20] = [1, 1, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1];
        const APERTURES: [&str; 5] = ["ƒ/8", "ƒ/5.6", "ƒ/11", "ƒ/4", "ƒ/2.8"];
        const SHUTTERS: [&str; 5] = ["1/125 s", "1/250 s", "1/60 s", "1/500 s", "1/30 s"];
        const FOCALS: [&str; 5] = ["24 mm", "35 mm", "50 mm", "70 mm", "16 mm"];
        const KEYWORDS: [&[&str]; 4] = [
            &["landscape", "sunset", "lake", "mountains"],
            &["landscape", "coast"],
            &["aurora", "night"],
            &["glacier", "ice"],
        ];
        // 2026-09-28 19:00 UTC.
        const SHOOT_START: i64 = 1_790_622_000;
        let photos = (0..20)
            .map(|i| {
                let settings = sample_settings(i);
                let (hour, minute) = (19 + i / 6, (i * 7) % 60);
                let mut photo = Photo {
                    id: i,
                    name: format!("DSC_0{}.ARW", 412 + i * 3),
                    folder: "2026-09 Iceland".into(),
                    captured: format!("Sep 28, 2026 · {hour:02}:{minute:02}"),
                    captured_at: SHOOT_START + ((hour - 19) * 3600 + minute * 60) as i64,
                    exif: Exif {
                        iso: if i % 4 == 3 { "ISO 400".into() } else { "ISO 100".into() },
                        focal: FOCALS[i % 5].into(),
                        aperture: APERTURES[i % 5].into(),
                        shutter: SHUTTERS[i % 5].into(),
                        lens: "24–70 mm ƒ/2.8".into(),
                        dimensions: "6000 × 4000".into(),
                        camera: "SONY ILCE-7M4".into(),
                        location: None,
                    },
                    origin: Origin::Sample(i),
                    settings: Settings::default(),
                    rating: RATINGS[i],
                    flag: if PICKED[i] == 1 { Flag::Picked } else { Flag::Unflagged },
                    label: String::new(),
                    quick_collection: i < 12 && PICKED[i] == 1,
                    keywords: KEYWORDS[if i == 0 { 0 } else { 1 + i % 3 }]
                        .iter()
                        .map(|k| k.to_string())
                        .collect(),
                    title: String::new(),
                    caption: String::new(),
                    history: vec![HistoryEntry {
                        key: "import".into(),
                        label: "Import".into(),
                        value: "Sep 28".into(),
                        settings: Settings::default(),
                    }],
                    history_cursor: 0,
                    snapshots: Vec::new(),
                    copy_of: None,
                    copy_name: String::new(),
                    edited_at: None,
                    proof: None,
                    import_batch: 0,
                    file_size: None,
                    content_hash: None,
                    as_shot: Some(SAMPLE_WHITE),
                    xmp: Default::default(),
                };
                for &(param, value) in settings {
                    photo.set_param(param, value);
                }
                photo
            })
            .collect();
        let five_stars = Collection {
            smart: Some(Smart::five_stars()),
            ..Collection::manual("five-stars", "Five stars", [])
        };
        Self::new(
            "Iceland 2026",
            photos,
            vec![
                Collection::manual("portfolio", "Portfolio", [0, 3, 9, 12, 16]),
                Collection::manual("print", "Print shortlist", [0, 3, 12]),
                five_stars,
            ],
            1,
        )
    }
}

/// The sample shoot, renumbered to start at photo `base` and marked as import `batch`, for adding
/// to an existing catalog.
pub fn sample_shoot(base: PhotoId, batch: usize) -> (Vec<Photo>, Vec<Collection>) {
    let sample = Catalog::sample();
    let photos = sample
        .photos
        .into_iter()
        .map(|mut photo| {
            photo.id += base;
            photo.import_batch = batch;
            photo
        })
        .collect();
    let collections = sample
        .collections
        .into_iter()
        .map(|mut c| {
            c.members = c.members.into_iter().map(|id| id + base).collect();
            c
        })
        .collect();
    (photos, collections)
}

/// Starting edits for the sample shoot. The hero frame matches the design's History panel.
fn sample_settings(index: usize) -> &'static [(Param, f32)] {
    match index {
        0 => &[
            (Param::Temp, 8.0),
            (Param::Exposure, 0.35),
            (Param::Highlights, -42.0),
            (Param::Shadows, 28.0),
            (Param::Vibrance, 16.0),
        ],
        1 => &[(Param::Exposure, 0.2), (Param::Vibrance, 12.0)],
        3 => &[(Param::Contrast, 15.0), (Param::Clarity, 10.0)],
        6 => &[(Param::Temp, -12.0), (Param::Highlights, -20.0)],
        9 => &[(Param::Shadows, 20.0), (Param::Vignette, -15.0)],
        _ => &[],
    }
}

/// Load the pixels for `origin` with the long edge at most `max_edge`; `None` means full size.
/// When the original's file isn't there, this is its smart preview, which is never larger than
/// `smart_preview::EDGE`.
pub fn load_source(origin: &Origin, max_edge: Option<u32>) -> Result<SourceImage, String> {
    match origin {
        Origin::Sample(i) => {
            let w = max_edge.unwrap_or(scene::FULL_WIDTH);
            Ok(scene::sample(*i).render(w, w * 2 / 3))
        }
        Origin::File { path } | Origin::ApplePhotos { path, .. } => {
            // Fetched ahead from where it can't be read on the spot (a page's Photos library).
            if let Some(fetched) = crate::fetched::get(origin, max_edge) {
                return Ok(fetched);
            }
            // With the original offline, its smart preview stands in if the catalog has one.
            if !path.exists()
                && let Some(stand_in) = crate::smart_preview::stand_in(origin, max_edge)
            {
                return Ok(stand_in);
            }
            decode::decode_file(path, max_edge)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_history_matches_the_design() {
        let catalog = Catalog::sample();
        let hero = catalog.photo(0);
        let rows: Vec<_> = hero.history.iter().map(|h| (h.label.as_str(), h.value.as_str())).collect();
        assert_eq!(
            rows,
            [
                ("Vibrance", "+16"),
                ("Shadows", "+28"),
                ("Highlights", "-42"),
                ("Exposure", "+0.35"),
                ("Temp", "5970 K"),
                ("Import", "Sep 28"),
            ]
        );
    }

    #[test]
    fn history_revert_brings_a_crop_back() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        let crop = crate::imaging::Crop { left: 0.1, top: 0.1, right: 0.7, bottom: 0.9, angle: 2.0 };
        photo.settings.crop = crop;
        photo.record("crop", "Crop", "");
        photo.set_param(Param::Exposure, 0.5);
        photo.settings.crop = crate::imaging::Crop::default();
        photo.record("crop-reset", "Reset crop", "");
        photo.revert_to(1);
        assert_eq!(photo.settings.crop, crop);
        photo.revert_to(2);
        assert_eq!(photo.settings.crop, crop, "the crop state itself");
    }

    #[test]
    fn an_edit_copy_is_a_photo_of_its_own_beside_its_original() {
        let mut catalog = Catalog::sample();
        let collection = catalog.collections.iter().position(|c| c.takes_photos()).expect("a collection");
        catalog.collections[collection].members.insert(4);
        {
            let original = catalog.photo_mut(4);
            original.settings.set(Param::Exposure, 1.0);
            (original.rating, original.title) = (4, "Dunes".into());
            original.keywords = vec!["sand".into()];
        }
        let copy = catalog.virtual_copy(4);
        catalog.collections[collection].members.insert(copy);
        let edit = catalog.add_edit(copy, Path::new("/shoot/day 1/DSC_0004-Edit.tif"), Some("3000 × 2000".into()), Some(1234), "Pixelmator Pro");
        let (original, photo) = (catalog.photo(4), catalog.photo(edit));
        assert_eq!((photo.name.as_str(), photo.folder.as_str()), ("DSC_0004-Edit.tif", "day 1"));
        assert!(matches!(&photo.origin, Origin::File { path } if path == Path::new("/shoot/day 1/DSC_0004-Edit.tif")));
        // The adjustments are in its pixels: it starts afresh, with one step saying where it came from.
        assert!(photo.settings.is_default() && !original.settings.is_default());
        assert_eq!(photo.history.len(), 1);
        assert_eq!((photo.history[0].label.as_str(), photo.history[0].value.as_str()), ("Edit copy", "Pixelmator Pro"));
        // It is the photo's metadata that carries over, and its place in time.
        assert_eq!((photo.rating, photo.title.as_str(), photo.keywords.as_slice()), (4, "Dunes", ["sand".to_string()].as_slice()));
        assert_eq!((photo.captured_at, &photo.captured), (original.captured_at, &original.captured));
        assert_eq!((photo.exif.dimensions.as_str(), photo.file_size), ("3000 × 2000", Some(1234)));
        // Made from a virtual copy, it is still a file of its own, not a copy of anything.
        assert!(!photo.is_virtual_copy() && photo.copy_name.is_empty() && photo.as_shot.is_none());
        assert!(catalog.collections[collection].members.contains(&edit), "it joins the original's collections");
    }

    #[test]
    fn a_proof_copy_is_a_virtual_copy_tagged_with_its_profile() {
        use crate::imaging::proof::Intent;
        let mut catalog = Catalog::sample();
        catalog.photo_mut(4).settings.set(Param::Saturation, 20.0);
        let setup = ProofSetup {
            profile: "Generic CMYK Profile".into(),
            path: "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc".into(),
            intent: Intent::Relative,
            simulate: true,
        };
        let copy = catalog.proof_copy(4, setup.clone());
        {
            let (master, proof) = (catalog.photo(4), catalog.photo(copy));
            assert!(proof.is_virtual_copy() && proof.copy_of == Some(4));
            assert_eq!(proof.proof.as_ref(), Some(&setup));
            assert_eq!(proof.copy_name, "Generic CMYK Profile", "named after its profile");
            assert_eq!((proof.history[0].label.as_str(), proof.history[0].value.as_str()), ("Proof copy", "Generic CMYK Profile"));
            assert_eq!(proof.settings, master.settings, "it starts from the photo as it is");
            assert!(master.proof.is_none(), "the photo it was made from is not a proof");
        }
        // A second for the same profile gets a name of its own; an ordinary copy is still Copy 1.
        let second = catalog.proof_copy(4, setup.clone());
        let plain = catalog.virtual_copy(4);
        assert_eq!(catalog.photo(second).copy_name, "Generic CMYK Profile 2");
        assert_eq!((catalog.photo(plain).copy_name.as_str(), &catalog.photo(plain).proof), ("Copy 1", &None));
        // What is stored reads back the same; a setup with no profile is no setup.
        assert_eq!(ProofSetup::from_json(&setup.to_json()), Some(setup));
        assert_eq!(ProofSetup::from_json(&serde_json::json!({ "profile": "", "path": "/x.icc" })), None);
        assert_eq!(ProofSetup::from_json(&serde_json::json!({ "intent": "relative" })), None);
    }

    #[test]
    fn virtual_copies_share_a_file_and_nothing_else() {
        let mut catalog = Catalog::sample();
        let before = catalog.len();
        catalog.photo_mut(4).rating = 3;
        catalog.photo_mut(4).add_snapshot("Base", Settings::default());
        let collection = catalog.collections[0].id.clone();
        let copy = catalog.virtual_copy(4);
        let second = catalog.virtual_copy(copy);
        assert_eq!(catalog.len(), before + 2);
        {
            let (master, a, b) = (catalog.photo(4), catalog.photo(copy), catalog.photo(second));
            assert_eq!((a.copy_of, b.copy_of), (Some(4), Some(4)), "a copy of a copy has the same master");
            assert_eq!((a.copy_name.as_str(), b.copy_name.as_str()), ("Copy 1", "Copy 2"));
            assert_eq!((a.name.as_str(), a.settings, a.rating), (master.name.as_str(), master.settings, 3));
            assert_eq!(a.snapshots, master.snapshots);
            assert_eq!(a.history[0].label, "Create virtual copy");
            assert_eq!(a.history.len(), master.history.len() + 1);
            assert!(!master.is_virtual_copy() && a.is_virtual_copy());
        }
        // Independent from here on.
        catalog.photo_mut(copy).settings.bw = true;
        catalog.photo_mut(copy).title = "Mono".into();
        catalog.photo_mut(copy).rating = 5;
        assert!(!catalog.photo(4).settings.bw && catalog.photo(4).title.is_empty() && catalog.photo(4).rating == 3);
        assert_eq!(catalog.copies_of(4), [copy, second]);
        assert_eq!(catalog.versions_of(second), [4, copy, second]);
        assert!(!catalog.collections.iter().any(|c| c.id == collection && c.members.contains(&copy)));

        // Set Copy as Master swaps the roles and keeps everyone's edits.
        let changed = catalog.set_copy_as_master(copy);
        assert_eq!(changed.len(), 3);
        assert_eq!((catalog.photo(copy).copy_of, catalog.photo(copy).copy_name.as_str()), (None, ""));
        assert_eq!((catalog.photo(4).copy_of, catalog.photo(4).copy_name.as_str()), (Some(copy), "Copy 1"));
        assert_eq!(catalog.photo(second).copy_of, Some(copy));
        assert!(catalog.photo(copy).settings.bw && !catalog.photo(4).settings.bw);
        assert!(catalog.set_copy_as_master(copy).is_empty(), "a master stays a master");
        // A fresh copy takes the first free name.
        let third = catalog.virtual_copy(copy);
        assert_eq!(catalog.photo(third).copy_name, "Copy 3");

        // Removing a copy leaves the others; removing the master promotes the oldest copy.
        assert!(catalog.remove_photos(&HashSet::from([second])).is_empty());
        let promoted = catalog.remove_photos(&HashSet::from([copy]));
        assert_eq!(promoted, [4, third]);
        assert_eq!((catalog.photo(4).copy_of, catalog.photo(4).copy_name.as_str()), (None, ""));
        assert_eq!(catalog.photo(third).copy_of, Some(4));
        assert_eq!(catalog.len(), before + 1);
    }

    #[test]
    fn history_is_unlimited_and_can_be_cleared() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(1);
        let before = photo.history.len();
        for i in 0..500 {
            photo.settings.set(Param::Exposure, i as f32 / 100.0);
            photo.record(format!("step-{i}"), "Exposure", "");
        }
        assert_eq!(photo.history.len(), before + 500, "no cap");
        // Clearing the steps above one keeps that one and what's older; from an older step
        // the photo stays where it is.
        photo.revert_to(300);
        let settings = photo.settings;
        photo.clear_history_above(100);
        assert_eq!((photo.history.len(), photo.history_cursor), (before + 400, 200));
        assert_eq!(photo.settings, settings);
        // From one of the cleared steps, the photo moves to the new newest.
        photo.revert_to(0);
        photo.revert_to(3);
        photo.clear_history_above(10);
        assert_eq!(photo.history_cursor, 0);
        assert_eq!(photo.settings, photo.history[0].settings);
        // Clear all: one step, the current state.
        photo.revert_to(5);
        let settings = photo.settings;
        photo.clear_history("Oct 3");
        assert_eq!((photo.history.len(), photo.history_cursor), (1, 0));
        assert_eq!(photo.settings, settings);
        assert_eq!(photo.history[0].settings, settings);
        // Edits and undo still work from there.
        photo.set_param(Param::Contrast, 20.0);
        photo.revert_to(1);
        assert_eq!(photo.settings, settings);
    }

    #[test]
    fn snapshots_stay_sorted_and_apply_as_a_history_step() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        let original = photo.settings;
        assert_eq!(photo.add_snapshot("warm", original), 0);
        photo.set_param(Param::Exposure, 1.5);
        let brighter = photo.settings;
        assert_eq!(photo.add_snapshot("Bright", brighter), 0);
        assert_eq!(photo.add_snapshot("zebra", brighter), 2);
        let names = |p: &Photo| p.snapshots.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(photo), ["Bright", "warm", "zebra"]);
        // Renaming re-sorts and keeps the settings.
        assert_eq!(photo.rename_snapshot(0, "yellow"), Some(1));
        assert_eq!(names(photo), ["warm", "yellow", "zebra"]);
        assert_eq!(photo.snapshots[1].settings, brighter);
        // Applying one is an undoable step.
        let steps = photo.history.len();
        photo.apply_snapshot(0);
        assert_eq!(photo.settings, original);
        assert_eq!(photo.history.len(), steps + 1);
        assert_eq!(photo.history[0].label, "Snapshot: warm");
        photo.revert_to(1);
        assert_eq!(photo.settings, brighter);
        // Update takes the current settings; delete removes it.
        photo.update_snapshot(0);
        assert_eq!(photo.snapshots[0].settings, brighter);
        assert_eq!(photo.remove_snapshot(2).map(|s| s.name), Some("zebra".into()));
        assert_eq!(photo.remove_snapshot(9), None);
        assert_eq!(names(photo), ["warm", "yellow"]);
    }

    #[test]
    fn aspect_comes_from_dimensions_and_the_crop() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        photo.exif.dimensions = "1170 × 2532".into();
        assert_eq!(photo.photo_aspect(), 1170.0 / 2532.0);
        photo.exif.dimensions = String::new();
        assert_eq!(photo.photo_aspect(), 1.5);
        photo.exif.dimensions = "6000 × 4000".into();
        // Half the width: a 3 × 4 crop of a 3 × 2 photo.
        photo.settings.crop = crate::imaging::Crop { left: 0.25, right: 0.75, ..Default::default() };
        assert!((photo.display_aspect() - 0.75).abs() < 1e-6);
    }

    #[test]
    fn labels_are_names_and_follow_a_rename() {
        let mut catalog = Catalog::sample();
        catalog.photo_mut(0).label = "Red".into();
        catalog.photo_mut(1).label = "Review".into();
        assert_eq!(catalog.label_index("red"), Some(0));
        // A label from another app's set has no colour here, but is kept.
        assert_eq!(catalog.label_index("Review"), None);
        assert_eq!(catalog.rename_label(0, "Select"), vec![0]);
        assert_eq!((catalog.photo(0).label.as_str(), catalog.label_index("Select")), ("Select", Some(0)));
        // Empty and duplicate names are refused.
        assert!(catalog.rename_label(1, "  ").is_empty() && catalog.rename_label(1, "select").is_empty());
        assert_eq!(catalog.label_names[1], "Yellow");
    }

    /// Collections are made, renamed, nested in sets and deleted; a set shows what the
    /// collections under it hold, smart ones included.
    #[test]
    fn collections_are_made_nested_renamed_and_deleted() {
        let mut catalog = Catalog::sample();
        let before = catalog.collections.len();
        let trips = catalog.create_collection("Trips", None, true, None);
        let iceland = catalog.create_collection("Iceland", Some(&trips), false, None);
        let best = catalog.create_collection(
            "Best",
            Some(&trips),
            false,
            Some(Smart { match_all: true, rules: vec![crate::smart::Rule { field: crate::smart::Field::Rating, op: crate::smart::Op::Is, value: "5".into() }] }),
        );
        assert_eq!(catalog.collections.len(), before + 3);
        assert!(catalog.collection(&trips).unwrap().set && !catalog.collection(&trips).unwrap().takes_photos());
        assert!(catalog.collection(&iceland).unwrap().takes_photos() && !catalog.collection(&best).unwrap().takes_photos());
        // Photos go into a plain collection, once each; not into a set or a smart one.
        assert_eq!(catalog.add_to_collection(&iceland, &[1, 2, 2, 7]), 3);
        assert_eq!(catalog.add_to_collection(&iceland, &[2, 8]), 1);
        assert_eq!(catalog.add_to_collection(&trips, &[1]) + catalog.add_to_collection(&best, &[1]), 0);
        assert_eq!(catalog.count(&Source::Collection(iceland.clone())), 4);
        let five = catalog.photos().iter().filter(|p| p.rating == 5).count();
        assert_eq!(catalog.count(&Source::Collection(best.clone())), five);
        // The set is everything under it, each photo once.
        let in_set = catalog.photos().iter().filter(|p| [1, 2, 7, 8].contains(&p.id) || p.rating == 5).count();
        assert_eq!(catalog.count(&Source::Collection(trips.clone())), in_set);
        // A smart collection follows the photos.
        catalog.photo_mut(1).rating = 5;
        assert_eq!(catalog.count(&Source::Collection(best.clone())), five + 1);
        assert_eq!(catalog.remove_from_collection(&iceland, &[1, 99]), 1);
        // Names are unique beside each other: a second "Iceland" in the set gets a number.
        let again = catalog.create_collection("iceland", Some(&trips), false, None);
        assert_eq!(catalog.collection(&again).unwrap().name, "iceland 2");
        assert_eq!(catalog.rename_collection(&again, "Iceland").as_deref(), Some("Iceland 2"));
        assert_eq!(catalog.rename_collection(&again, "  Norway ").as_deref(), Some("Norway"));
        assert_eq!(catalog.rename_collection("no-such", "x"), None);
        // Sets nest, but never into themselves or their own insides.
        let years = catalog.create_collection("2026", None, true, None);
        assert!(catalog.move_collection(&trips, Some(&years)));
        assert!(!catalog.move_collection(&years, Some(&trips)) && !catalog.move_collection(&years, Some(&years)));
        assert!(!catalog.move_collection(&iceland, Some(&best)), "only a set holds collections");
        assert_eq!(catalog.count(&Source::Collection(years.clone())), catalog.count(&Source::Collection(trips.clone())));
        assert!(catalog.move_collection(&again, None) && catalog.collection(&again).unwrap().parent.is_none());
        // The panel lists sets first, then by name.
        let top: Vec<&str> = catalog.collections_in(None, &None).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(top[0], "2026");
        assert!(top.windows(2).skip(1).all(|pair| pair[0].to_lowercase() <= pair[1].to_lowercase()), "{top:?}");
        // The target is a collection that takes photos, and goes when it does.
        catalog.target = Some(iceland.clone());
        assert_eq!(catalog.target_collection().map(|c| c.id.as_str()), Some(iceland.as_str()));
        catalog.target = Some(best.clone());
        assert!(catalog.target_collection().is_none(), "not a smart one");
        catalog.target = Some(iceland.clone());
        // Deleting the outer set takes what is in it; the photos stay.
        let photos = catalog.photos().len();
        assert_eq!(catalog.delete_collection(&years), 4);
        assert!(catalog.collection(&iceland).is_none() && catalog.collection(&again).is_some() && catalog.target.is_none());
        assert_eq!((catalog.photos().len(), catalog.collections.len()), (photos, before + 1));
    }

    #[test]
    fn a_develop_edit_stamps_the_photo() {
        let mut catalog = Catalog::sample();
        catalog.photo_mut(2).edited_at = None;
        let now = chrono::Utc::now().timestamp();
        catalog.photo_mut(2).set_param(Param::Exposure, 0.5);
        let stamped = catalog.photo(2).edited_at.expect("an edit date");
        assert!((stamped - now).abs() <= 2);
        // A rating is not a develop edit.
        catalog.photo_mut(4).edited_at = None;
        catalog.photo_mut(4).rating = 5;
        assert!(catalog.photo(4).edited_at.is_none());
    }

    #[test]
    fn removed_photos_leave_the_catalog_and_its_collections() {
        let mut catalog = Catalog::sample();
        let member = *catalog.collections[0].members.iter().next().unwrap();
        let before = catalog.len();
        catalog.remove_photos(&HashSet::from([member]));
        assert_eq!(catalog.len(), before - 1);
        assert!(!catalog.contains(member) && !catalog.collections[0].members.contains(&member));
        // The index still finds everything that's left.
        let last = catalog.photos().last().unwrap().id;
        assert_eq!(catalog.photo(last).id, last);
    }

    #[test]
    fn the_sample_shoot_renumbers_photos_and_collection_members() {
        let (photos, collections) = sample_shoot(100, 4);
        assert_eq!(photos.len(), 20);
        assert_eq!(photos[0].id, 100);
        assert!(photos.iter().all(|p| p.import_batch == 4));
        let portfolio = collections.iter().find(|c| c.id == "portfolio").unwrap();
        assert!(portfolio.members.contains(&100) && portfolio.members.contains(&103));
        assert!(portfolio.members.iter().all(|&id| (100..120).contains(&id)));
    }

    #[test]
    fn repeated_edits_collapse_and_reverting_then_editing_drops_newer_states() {
        let mut photo = Catalog::sample().photos[2].clone();
        photo.set_param(Param::Contrast, 10.0);
        photo.set_param(Param::Contrast, 20.0);
        assert_eq!(photo.history.len(), 2);
        photo.set_param(Param::Clarity, 5.0);
        photo.revert_to(1);
        assert_eq!(photo.settings.get(Param::Clarity), 0.0);
        photo.set_param(Param::Dehaze, 5.0);
        assert_eq!(photo.history.len(), 3);
        assert_eq!(photo.history[0].label, "Dehaze");
        assert_eq!(photo.history[1].label, "Contrast");
    }
}
