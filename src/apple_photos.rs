//! Read-only importer for Apple Photos libraries (`*.photoslibrary`).
//!
//! The library is never modified: `database/Photos.sqlite` and its `-wal` journal are copied into
//! a fresh private temp directory, the copy is opened (SQLite rebuilds the WAL index from the
//! journal, so Photos.app's live database is never opened or locked), read with a handful of
//! set-based queries and then deleted.
//!
//! The Photos schema is private and drifts between macOS releases, so entity numbers and join-table
//! columns are discovered at runtime from `Z_PRIMARYKEY` and `PRAGMA table_info`. Optional tables
//! and columns degrade to empty values instead of failing.
//!
//! Verified against macOS 26 (Photos.sqlite with `ZASSET`, entities Asset=3, Album=33,
//! AdditionalAssetAttributes=1, Keyword=52, join tables `Z_33ASSETS` and `Z_1KEYWORDS`).

//!
//! The reading is [`reader`]'s, on a Mac. Anywhere else there is no Photos library, and this
//! is only the shapes an import is described in.

use std::io;
use std::path::PathBuf;

// (Only the page folds a journal in, and the tests.)
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod journal;
#[cfg(any(target_os = "macos", target_family = "wasm"))]
mod reader;
#[cfg(target_os = "macos")]
pub use reader::read_library;
#[cfg(target_family = "wasm")]
mod paged;
#[cfg(target_family = "wasm")]
pub use reader::{read_bytes, read_paged};

#[derive(Clone, Debug, PartialEq)]
pub enum MediaKind {
    Photo,
    Video,
}

#[derive(Clone, Debug)]
pub struct ApplePhoto {
    pub uuid: String,
    pub kind: MediaKind,
    /// Absolute path of the original inside the library bundle.
    pub original: PathBuf,
    /// Whether the original is present on disk (false when only in iCloud).
    pub available: bool,
    /// e.g. "IMG_1234.HEIC" (fallback: the library's internal file name).
    pub original_filename: String,
    #[allow(dead_code, reason = "kept for format filters (backlog L32)")]
    pub uti: Option<String>,
    /// Seconds since the Unix epoch.
    pub created: i64,
    /// Seconds east of UTC for the capture, when known.
    pub timezone_offset: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub favorite: bool,
    pub hidden: bool,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    #[allow(dead_code, reason = "kept for the Map module (backlog L38)")]
    pub location: Option<(f64, f64)>,
    pub iso: Option<f64>,
    pub aperture: Option<f64>,
    pub shutter_speed: Option<f64>,
    pub focal_length: Option<f64>,
    pub lens_model: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    /// UUIDs of the user albums containing this asset.
    pub albums: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AppleAlbum {
    pub uuid: String,
    pub title: String,
    /// Folder titles from the root, e.g. ["Trips", "2026"].
    pub folders: Vec<String>,
}

#[derive(Debug)]
pub struct LibraryContents {
    pub photos: Vec<ApplePhoto>,
    pub albums: Vec<AppleAlbum>,
}

// A page reads a library in a worker, which is another running of the app with memory of
// its own: what it read comes back as text.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
impl LibraryContents {
    /// Everything that was read, as JSON: each photo and album a list of its parts, in the
    /// order they are declared in.
    pub fn to_json(&self) -> String {
        use serde_json::json;
        let photos: Vec<_> = self
            .photos
            .iter()
            .map(|p| {
                json!([
                    p.uuid, p.kind == MediaKind::Video, p.original.to_string_lossy(), p.available, p.original_filename, p.uti, p.created,
                    p.timezone_offset, p.width, p.height, p.favorite, p.hidden, p.title, p.caption, p.keywords, p.location, p.iso, p.aperture,
                    p.shutter_speed, p.focal_length, p.lens_model, p.camera_make, p.camera_model, p.albums,
                ])
            })
            .collect();
        let albums: Vec<_> = self.albums.iter().map(|a| json!([a.uuid, a.title, a.folders])).collect();
        json!({ "photos": photos, "albums": albums }).to_string()
    }

    /// What [`Self::to_json`] wrote. `None` for text that isn't that.
    pub fn from_json(text: &str) -> Option<Self> {
        use serde_json::Value;
        let read: Value = serde_json::from_str(text).ok()?;
        let text = |v: &Value| v.as_str().map(String::from);
        let texts = |v: &Value| v.as_array().into_iter().flatten().filter_map(text).collect::<Vec<_>>();
        let photos = read["photos"]
            .as_array()?
            .iter()
            .map(|p| {
                Some(ApplePhoto {
                    uuid: text(&p[0])?,
                    kind: if p[1].as_bool()? { MediaKind::Video } else { MediaKind::Photo },
                    original: PathBuf::from(p[2].as_str()?),
                    available: p[3].as_bool()?,
                    original_filename: text(&p[4])?,
                    uti: text(&p[5]),
                    created: p[6].as_i64()?,
                    timezone_offset: p[7].as_i64().and_then(|offset| i32::try_from(offset).ok()),
                    width: p[8].as_u64()? as u32,
                    height: p[9].as_u64()? as u32,
                    favorite: p[10].as_bool()?,
                    hidden: p[11].as_bool()?,
                    title: text(&p[12]),
                    caption: text(&p[13]),
                    keywords: texts(&p[14]),
                    location: p[15][0].as_f64().zip(p[15][1].as_f64()),
                    iso: p[16].as_f64(),
                    aperture: p[17].as_f64(),
                    shutter_speed: p[18].as_f64(),
                    focal_length: p[19].as_f64(),
                    lens_model: text(&p[20]),
                    camera_make: text(&p[21]),
                    camera_model: text(&p[22]),
                    albums: texts(&p[23]),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let albums = read["albums"].as_array()?.iter().map(|a| Some(AppleAlbum { uuid: text(&a[0])?, title: text(&a[1])?, folders: texts(&a[2]) })).collect::<Option<Vec<_>>>()?;
        Some(LibraryContents { photos, albums })
    }
}

#[derive(Debug)]
pub enum ReadError {
    /// macOS privacy protection blocked access (EPERM/EACCES on the library) — the app needs Full Disk Access.
    PermissionDenied(PathBuf),
    NotALibrary(PathBuf),
    UnsupportedSchema(String),
    Io(io::Error),
    Sqlite(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(target_os = "macos")]
            ReadError::PermissionDenied(p) => write!(
                f,
                "macOS blocked access to the Photos library at {}. Grant this app Full Disk Access \
                 in System Settings > Privacy & Security > Full Disk Access, then try again.",
                p.display()
            ),
            #[cfg(not(target_os = "macos"))]
            ReadError::PermissionDenied(p) => write!(
                f,
                "Couldn't read the photo library at {} because access was denied. Check your permissions, then try again.",
                p.display()
            ),
            ReadError::NotALibrary(p) => write!(
                f,
                "{} is not an Apple Photos library (expected a .photoslibrary bundle containing \
                 database/Photos.sqlite).",
                p.display()
            ),
            ReadError::UnsupportedSchema(msg) => write!(
                f,
                "This Photos library format is not supported: {msg}. Open the library once in a \
                 current version of Photos to upgrade it, then try again."
            ),
            ReadError::Io(e) => write!(f, "I/O error while reading the Photos library: {e}"),
            ReadError::Sqlite(e) => write!(f, "Could not read the Photos database: {e}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(e) => Some(e),
            _ => None,
        }
    }
}

/// `~/Pictures/Photos Library.photoslibrary` if it exists.
pub fn default_library() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home)
        .join("Pictures")
        .join("Photos Library.photoslibrary");
    path.is_dir().then_some(path)
}

/// How a library's database stood at some moment: the size and date of its file and of the
/// journal beside it. The library has changed if this has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp([Option<(u64, Option<std::time::SystemTime>)>; 2]);

impl Stamp {
    /// From what is known of the two files without a disk to ask: each one's size, and when
    /// it was last written in milliseconds since 1970.
    #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
    pub fn of(database: (u64, f64), journal: Option<(u64, f64)>) -> Self {
        let at = |(size, written): (u64, f64)| (size, Some(std::time::UNIX_EPOCH + std::time::Duration::from_millis(written.max(0.0) as u64)));
        Stamp([Some(at(database)), journal.map(at)])
    }
}

/// The library's stamp now, or `None` if its database can't be seen (the library isn't
/// there, or macOS keeps it from this app).
pub fn stamp(library: &std::path::Path) -> Option<Stamp> {
    let database = library.join("database");
    let of = |name: &str| std::fs::metadata(database.join(name)).ok().map(|file| (file.len(), file.modified().ok()));
    let stamp = Stamp([of("Photos.sqlite"), of("Photos.sqlite-wal")]);
    stamp.0[0].is_some().then_some(stamp)
}

/// Nowhere but on a Mac is there a Photos library to read where it lies. (A page reads one
/// from its bytes, with `read_bytes`.)
#[cfg(not(target_os = "macos"))]
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub fn read_library(library: &std::path::Path) -> Result<LibraryContents, ReadError> {
    Err(ReadError::NotALibrary(library.to_path_buf()))
}

/// A made-up Photos library for tests to read, and to change the way Photos would.
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod fixture {
    use std::path::{Path, PathBuf};

    /// A library in `dir` with three photos (`P1` to `P3`, the first a favourite with a
    /// title and a keyword), a video, and the album "Trips" holding the first two photos.
    pub fn library(dir: &Path) -> PathBuf {
        let library = dir.join("Test.photoslibrary");
        std::fs::create_dir_all(library.join("database")).unwrap();
        std::fs::create_dir_all(library.join("originals/A")).unwrap();
        for name in ["P1.jpg", "P2.jpg", "P3.jpg"] {
            std::fs::write(library.join("originals/A").join(name), b"fake").unwrap();
        }
        run(
            &library,
            r#"
            CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER PRIMARY KEY, Z_NAME VARCHAR, Z_SUPER INTEGER, Z_MAX INTEGER);
            INSERT INTO Z_PRIMARYKEY VALUES (2,'AdditionalAssetAttributes',0,0),(5,'Asset',0,0),
                (6,'GenericAlbum',0,0),(7,'Album',6,0),(8,'Folder',6,0),(9,'Keyword',0,0);
            CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZDIRECTORY VARCHAR,
                ZFILENAME VARCHAR, ZKIND INTEGER, ZDATECREATED TIMESTAMP, ZWIDTH INTEGER, ZHEIGHT INTEGER,
                ZFAVORITE INTEGER, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER, ZSAVEDASSETTYPE INTEGER,
                ZLATITUDE FLOAT, ZLONGITUDE FLOAT, ZUNIFORMTYPEIDENTIFIER VARCHAR);
            INSERT INTO ZASSET VALUES
                (1,5,'P1','A','P1.jpg',0,0.0,300,200,1,0,0,6,-180.0,-180.0,'public.jpeg'),
                (2,5,'P2','A','P2.jpg',0,60.0,300,200,0,0,0,6,-180.0,-180.0,'public.jpeg'),
                (3,5,'P3','A','P3.jpg',0,120.0,300,200,0,0,0,6,-180.0,-180.0,'public.jpeg'),
                (4,5,'V1','A','V1.mov',1,180.0,1920,1080,0,0,0,6,-180.0,-180.0,'com.apple.quicktime-movie');
            CREATE TABLE ZASSETDESCRIPTION (Z_PK INTEGER PRIMARY KEY, ZASSETATTRIBUTES INTEGER, ZLONGDESCRIPTION VARCHAR);
            CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER,
                ZASSETDESCRIPTION INTEGER, ZORIGINALFILENAME VARCHAR, ZTITLE VARCHAR, ZTIMEZONEOFFSET INTEGER);
            INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES (10,1,NULL,'IMG_0001.JPG','Sunset',0),
                (11,2,NULL,'IMG_0002.JPG',NULL,0),(12,3,NULL,'IMG_0003.JPG',NULL,0);
            CREATE TABLE ZEXTENDEDATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER, ZISO INTEGER,
                ZAPERTURE FLOAT, ZSHUTTERSPEED FLOAT, ZFOCALLENGTH FLOAT, ZLENSMODEL VARCHAR,
                ZCAMERAMAKE VARCHAR, ZCAMERAMODEL VARCHAR, ZTIMEZONEOFFSET INTEGER, ZTIMEZONENAME VARCHAR);
            CREATE TABLE ZKEYWORD (Z_PK INTEGER PRIMARY KEY, ZTITLE VARCHAR);
            INSERT INTO ZKEYWORD VALUES (40,'beach');
            CREATE TABLE Z_2KEYWORDS (Z_2ASSETATTRIBUTES INTEGER, Z_9KEYWORDS INTEGER);
            INSERT INTO Z_2KEYWORDS VALUES (10,40);
            CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZTITLE VARCHAR,
                ZKIND INTEGER, ZTRASHEDSTATE INTEGER, ZPARENTFOLDER INTEGER);
            INSERT INTO ZGENERICALBUM VALUES (50,8,'ROOT',NULL,3999,0,NULL),(53,7,'AL-TRIPS','Trips',2,0,50);
            CREATE TABLE Z_7ASSETS (Z_7ALBUMS INTEGER, Z_5ASSETS INTEGER, Z_FOK_5ASSETS INTEGER);
            INSERT INTO Z_7ASSETS VALUES (53,1,1),(53,2,2);
            "#,
        );
        library
    }

    /// Change the library's database, as Photos does when something is done in it.
    pub fn run(library: &Path, sql: &str) {
        let database = rusqlite::Connection::open(library.join("database/Photos.sqlite")).unwrap();
        database.execute_batch(sql).unwrap();
    }

    /// A photo added in Photos: asset number `pk`, known to the library as `uuid`.
    pub fn add_photo(library: &Path, pk: i64, uuid: &str) {
        std::fs::write(library.join("originals/A").join(format!("{uuid}.jpg")), b"fake").unwrap();
        run(
            library,
            &format!(
                "INSERT INTO ZASSET VALUES ({pk},5,'{uuid}','A','{uuid}.jpg',0,{pk}.0,300,200,0,0,0,6,-180.0,-180.0,'public.jpeg');
                 INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES ({pk}0,{pk},NULL,'{uuid}.JPG',NULL,0);"
            ),
        );
    }
}
