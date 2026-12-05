//! Reading a Photos library's database (see the module above for how, and why a copy).

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
#[cfg(not(target_family = "wasm"))]
use rusqlite::OpenFlags;
use rusqlite::types::ValueRef;

use super::*;

impl From<rusqlite::Error> for ReadError {
    fn from(e: rusqlite::Error) -> Self {
        ReadError::Sqlite(e.to_string())
    }
}

/// Read every non-trashed asset (photos and videos; include hidden ones, flagged via `hidden`)
/// and every non-trashed user album. Must not modify the library.
#[cfg(not(target_family = "wasm"))]
pub fn read_library(library: &Path) -> Result<LibraryContents, ReadError> {
    let library = std::path::absolute(library).unwrap_or_else(|_| library.to_path_buf());
    let db_dir = check_library(&library)?;

    let copy = TempCopy::create().map_err(ReadError::Io)?;
    let db_path = copy_database(&db_dir, copy.path()).map_err(|e| io_err(e, &library))?;

    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Belt and braces: this is our private copy, but nothing here should ever write.
    conn.execute_batch("PRAGMA query_only = ON;")?;
    let contents = read_open(&conn, &library, &|original| std::fs::metadata(original).is_ok_and(|m| m.is_file()));
    drop(conn);
    drop(copy);
    contents
}

/// The same reading, of a library that is only its bytes: `database` is `Photos.sqlite` and
/// `journal` the `Photos.sqlite-wal` beside it (empty if there is none). A page reads a
/// library this way. `library` is the path its originals are to be known by, and `exists`
/// says whether the original at such a path is there.
#[cfg_attr(not(any(target_family = "wasm", test)), allow(dead_code))]
pub fn read_bytes(library: &Path, mut database: Vec<u8>, journal: &[u8], exists: &dyn Fn(&Path) -> bool) -> Result<LibraryContents, ReadError> {
    super::journal::fold(&mut database, journal);
    let mut conn = Connection::open_in_memory()?;
    // SAFETY: the connection reads these bytes where they are and never writes to them. It
    // is dropped below, before they are.
    let bytes: &'static [u8] = unsafe { std::slice::from_raw_parts(database.as_ptr(), database.len()) };
    conn.deserialize_bytes(rusqlite::MAIN_DB, bytes)?;
    let contents = read_open(&conn, library, exists);
    drop(conn);
    drop(database);
    contents
}

/// The same reading again, of a library whose database is not here even as bytes: `read`
/// reads any piece of the `size` bytes of `Photos.sqlite` where it lies, and SQLite asks
/// for the pieces it wants (see `paged`). `journal` is the whole of `Photos.sqlite-wal`,
/// which is small beside the database. A page's worker reads a library this way.
#[cfg(target_family = "wasm")]
pub fn read_paged(library: &Path, size: usize, read: super::paged::Read, journal: &[u8], exists: &dyn Fn(&Path) -> bool) -> Result<LibraryContents, ReadError> {
    let mut head = [0; 100];
    if size < head.len() || !read(0, &mut head) {
        return Err(ReadError::NotALibrary(library.to_path_buf()));
    }
    let folded = super::journal::Folded::new(&head, size, journal);
    let conn = super::paged::open(folded, size, read).map_err(ReadError::Sqlite)?;
    // (A sort that outgrows memory would otherwise ask for a file to spill into.)
    let contents = conn.execute_batch("PRAGMA query_only = ON; PRAGMA temp_store = MEMORY;").map_err(ReadError::from).and_then(|()| read_open(&conn, library, exists));
    drop(conn);
    super::paged::close();
    contents
}

/// What an open Photos database holds.
fn read_open(conn: &Connection, library: &Path, exists: &dyn Fn(&Path) -> bool) -> Result<LibraryContents, ReadError> {
    let schema = Schema::load(conn)?;
    let originals = library.join("originals");
    let albums = read_albums(conn, &schema)?;
    let album_uuids: HashMap<i64, String> =
        albums.iter().map(|(pk, a)| (*pk, a.uuid.clone())).collect();
    let mut keywords = read_keywords(conn, &schema)?;
    let mut memberships = read_memberships(conn, &schema, &album_uuids)?;
    let photos = read_assets(conn, &schema, &originals, exists, &mut keywords, &mut memberships)?;
    Ok(LibraryContents {
        photos,
        albums: albums.into_iter().map(|(_, a)| a).collect(),
    })
}

// ---------------------------------------------------------------------------------------------
// Library validation and database copy
// ---------------------------------------------------------------------------------------------

/// 2001-01-01T00:00:00Z (Core Data reference date) in Unix seconds.
const CORE_DATA_EPOCH: f64 = 978_307_200.0;
const KIND_USER_ALBUM: i64 = 2;
const KIND_USER_FOLDER: i64 = 4000;
/// `ZSAVEDASSETTYPE` of assets that belong to iCloud *shared albums*, not to the library itself.
const SAVED_TYPE_CLOUD_SHARED: i64 = 4;

#[cfg(not(target_family = "wasm"))]
fn io_err(e: io::Error, library: &Path) -> ReadError {
    if e.kind() == io::ErrorKind::PermissionDenied {
        ReadError::PermissionDenied(library.to_path_buf())
    } else {
        ReadError::Io(e)
    }
}

/// Validates the bundle layout and returns its `database` directory.
#[cfg(not(target_family = "wasm"))]
fn check_library(library: &Path) -> Result<PathBuf, ReadError> {
    let not_lib = || ReadError::NotALibrary(library.to_path_buf());
    match std::fs::metadata(library) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(not_lib()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(not_lib()),
        Err(e) => return Err(io_err(e, library)),
    }
    let db_dir = library.join("database");
    match std::fs::metadata(db_dir.join("Photos.sqlite")) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(not_lib()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(not_lib());
        }
        Err(e) => return Err(io_err(e, library)),
    }
    if !library.join("originals").is_dir() && library.join("Masters").is_dir() {
        return Err(ReadError::UnsupportedSchema(
            "pre-Photos 5 library layout (Masters/) is not supported".into(),
        ));
    }
    Ok(db_dir)
}

/// A private, uniquely named temp directory that is removed on drop.
#[cfg(not(target_family = "wasm"))]
struct TempCopy(PathBuf);

#[cfg(not(target_family = "wasm"))]
impl TempCopy {
    fn create() -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "laika-photos-{}-{nanos}-{n}",
            std::process::id()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700); // the copy holds personal data
        }
        builder.create(&dir)?;
        Ok(TempCopy(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for TempCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(not(target_family = "wasm"))]
fn file_stamp(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}

/// Copies `Photos.sqlite` and its `-wal` journal into `dest`. The `-shm` file is deliberately
/// not copied: it is only an index of the WAL that SQLite rebuilds on open, and a copy taken at a
/// slightly different instant than the WAL could disagree with it. If Photos writes while we
/// copy, the copy is retried so the database and WAL form a consistent pair.
#[cfg(not(target_family = "wasm"))]
fn copy_database(db_dir: &Path, dest: &Path) -> io::Result<PathBuf> {
    let src_db = db_dir.join("Photos.sqlite");
    let src_wal = db_dir.join("Photos.sqlite-wal");
    let dst_db = dest.join("Photos.sqlite");
    let dst_wal = dest.join("Photos.sqlite-wal");
    for attempt in 0..4 {
        let before = (file_stamp(&src_db), file_stamp(&src_wal));
        let _ = std::fs::remove_file(&dst_db);
        let _ = std::fs::remove_file(&dst_wal);
        std::fs::copy(&src_db, &dst_db)?;
        match std::fs::copy(&src_wal, &dst_wal) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let after = (file_stamp(&src_db), file_stamp(&src_wal));
        if before == after || attempt == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    Ok(dst_db)
}

// ---------------------------------------------------------------------------------------------
// Schema discovery
// ---------------------------------------------------------------------------------------------

struct Schema {
    /// Core Data entity name -> Z_ENT.
    entities: HashMap<String, i64>,
    /// Table name -> column names (only tables we looked up and that exist).
    columns: HashMap<String, Vec<String>>,
}

impl Schema {
    fn load(conn: &Connection) -> Result<Self, ReadError> {
        let mut schema = Schema {
            entities: HashMap::new(),
            columns: HashMap::new(),
        };
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        for t in &tables {
            if t.starts_with('Z') && !t.starts_with("Z_RT_") {
                let cols: Vec<String> = conn
                    .prepare(&format!(
                        "SELECT name FROM pragma_table_info({})",
                        quote_str(t)
                    ))?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<_, _>>()?;
                schema.columns.insert(t.clone(), cols);
            }
        }
        if schema.has_table("Z_PRIMARYKEY") {
            let mut stmt = conn.prepare("SELECT Z_ENT, Z_NAME FROM Z_PRIMARYKEY")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get_ref(0)?.as_i64().ok(),
                    r.get_ref(1)?.as_str().ok().map(str::to_owned),
                ))
            })?;
            for row in rows {
                if let (Some(ent), Some(name)) = row? {
                    schema.entities.insert(name, ent);
                }
            }
        }
        if !schema.has_table("ZASSET") {
            let hint = if schema.has_table("ZGENERICASSET") {
                " (this is a macOS 10.15-era database using ZGENERICASSET)"
            } else {
                ""
            };
            return Err(ReadError::UnsupportedSchema(format!(
                "no ZASSET table{hint}"
            )));
        }
        for col in ["Z_PK", "ZUUID", "ZKIND", "ZDIRECTORY", "ZFILENAME"] {
            if !schema.has("ZASSET", col) {
                return Err(ReadError::UnsupportedSchema(format!(
                    "ZASSET has no {col} column"
                )));
            }
        }
        Ok(schema)
    }

    fn has_table(&self, table: &str) -> bool {
        self.columns.contains_key(table)
    }

    fn has(&self, table: &str, col: &str) -> bool {
        self.columns
            .get(table)
            .is_some_and(|c| c.iter().any(|x| x == col))
    }

    /// `alias.col` if the column exists, otherwise `NULL`.
    fn sel(&self, alias: &str, table: &str, col: &str) -> String {
        if self.has(table, col) {
            format!("{alias}.{col}")
        } else {
            "NULL".into()
        }
    }

    fn ent(&self, name: &str) -> Option<i64> {
        self.entities.get(name).copied()
    }

    /// Finds a column in a join table: the exact `preferred` name if present, otherwise the first
    /// column ending with `suffix` (ignoring Core Data ordering columns `Z_FOK_*`).
    fn join_col(&self, table: &str, preferred: Option<String>, suffix: &str) -> Option<String> {
        let cols = self.columns.get(table)?;
        if let Some(p) = preferred.filter(|p| cols.contains(p)) {
            return Some(p);
        }
        cols.iter()
            .find(|c| c.starts_with("Z_") && !c.starts_with("Z_FOK_") && c.ends_with(suffix))
            .cloned()
    }
}

fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// ---------------------------------------------------------------------------------------------
// Value helpers (types are not enforced by SQLite, so be lenient)
// ---------------------------------------------------------------------------------------------

fn v_i64(v: ValueRef<'_>) -> Option<i64> {
    match v {
        ValueRef::Integer(i) => Some(i),
        ValueRef::Real(f) if f.is_finite() => Some(f as i64),
        ValueRef::Text(t) => std::str::from_utf8(t).ok()?.trim().parse().ok(),
        _ => None,
    }
}

fn v_f64(v: ValueRef<'_>) -> Option<f64> {
    match v {
        ValueRef::Integer(i) => Some(i as f64),
        ValueRef::Real(f) if f.is_finite() => Some(f),
        ValueRef::Text(t) => std::str::from_utf8(t).ok()?.trim().parse().ok(),
        _ => None,
    }
}

/// Non-empty (after trimming) text.
fn v_str(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Text(t) => {
            let s = String::from_utf8_lossy(t);
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_owned())
        }
        _ => None,
    }
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|x| *x > 0.0)
}

// ---------------------------------------------------------------------------------------------
// Albums
// ---------------------------------------------------------------------------------------------

struct AlbumRow {
    ent: Option<i64>,
    kind: Option<i64>,
    title: Option<String>,
    uuid: Option<String>,
    parent: Option<i64>,
    trashed: bool,
}

/// Non-trashed user albums keyed by Z_PK, ordered by Z_PK.
fn read_albums(conn: &Connection, s: &Schema) -> Result<Vec<(i64, AppleAlbum)>, ReadError> {
    const T: &str = "ZGENERICALBUM";
    if !s.has(T, "Z_PK") || !s.has(T, "ZKIND") || !s.has(T, "ZUUID") {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT g.Z_PK, {}, g.ZKIND, {}, g.ZUUID, {}, {} FROM ZGENERICALBUM g ORDER BY g.Z_PK",
        s.sel("g", T, "Z_ENT"),
        s.sel("g", T, "ZTITLE"),
        s.sel("g", T, "ZPARENTFOLDER"),
        s.sel("g", T, "ZTRASHEDSTATE"),
    );
    let mut rows: Vec<(i64, AlbumRow)> = Vec::new();
    let mut stmt = conn.prepare(&sql)?;
    let mut q = stmt.query([])?;
    while let Some(r) = q.next()? {
        let Some(pk) = v_i64(r.get_ref(0)?) else {
            continue;
        };
        rows.push((
            pk,
            AlbumRow {
                ent: v_i64(r.get_ref(1)?),
                kind: v_i64(r.get_ref(2)?),
                title: v_str(r.get_ref(3)?),
                uuid: v_str(r.get_ref(4)?),
                parent: v_i64(r.get_ref(5)?),
                trashed: v_i64(r.get_ref(6)?).unwrap_or(0) != 0,
            },
        ));
    }
    let by_pk: HashMap<i64, &AlbumRow> = rows.iter().map(|(pk, r)| (*pk, r)).collect();
    let album_ent = s.ent("Album");

    let mut out = Vec::new();
    'albums: for (pk, row) in &rows {
        if row.kind != Some(KIND_USER_ALBUM) || row.trashed {
            continue;
        }
        if let (Some(want), Some(have)) = (album_ent, row.ent)
            && want != have
        {
            continue;
        }
        let Some(uuid) = row.uuid.clone() else {
            continue;
        };
        let mut folders = Vec::new();
        let mut seen = HashSet::from([*pk]);
        let mut parent = row.parent;
        while let Some(ppk) = parent {
            if !seen.insert(ppk) {
                break; // cycle guard
            }
            let Some(folder) = by_pk.get(&ppk) else { break };
            if folder.trashed {
                continue 'albums; // album lives in a deleted folder
            }
            if folder.kind != Some(KIND_USER_FOLDER) {
                break; // reached the (untitled) root folder
            }
            folders.push(
                folder
                    .title
                    .clone()
                    .unwrap_or_else(|| "Untitled Folder".into()),
            );
            parent = folder.parent;
        }
        folders.reverse();
        let title = row.title.clone().unwrap_or_else(|| "Untitled Album".into());
        out.push((
            *pk,
            AppleAlbum {
                uuid,
                title,
                folders,
            },
        ));
    }
    Ok(out)
}

/// Asset Z_PK -> UUIDs of the (already filtered) user albums containing it.
fn read_memberships(
    conn: &Connection,
    s: &Schema,
    album_uuids: &HashMap<i64, String>,
) -> Result<HashMap<i64, Vec<String>>, ReadError> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    let Some(album_ent) = s.ent("Album") else {
        return Ok(out);
    };
    let table = format!("Z_{album_ent}ASSETS");
    let album_col = s.join_col(&table, Some(format!("Z_{album_ent}ALBUMS")), "ALBUMS");
    let asset_col = s.join_col(
        &table,
        s.ent("Asset").map(|e| format!("Z_{e}ASSETS")),
        "ASSETS",
    );
    let (Some(album_col), Some(asset_col)) = (album_col, asset_col) else {
        return Ok(out);
    };
    let sql = format!(
        "SELECT {}, {} FROM {} ORDER BY 1",
        quote_ident(&album_col),
        quote_ident(&asset_col),
        quote_ident(&table)
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut q = stmt.query([])?;
    while let Some(r) = q.next()? {
        let (Some(album), Some(asset)) = (v_i64(r.get_ref(0)?), v_i64(r.get_ref(1)?)) else {
            continue;
        };
        if let Some(uuid) = album_uuids.get(&album) {
            let list = out.entry(asset).or_default();
            if !list.contains(uuid) {
                list.push(uuid.clone());
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Keywords
// ---------------------------------------------------------------------------------------------

/// Asset Z_PK -> sorted, de-duplicated keyword titles.
fn read_keywords(conn: &Connection, s: &Schema) -> Result<HashMap<i64, Vec<String>>, ReadError> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    const AA: &str = "ZADDITIONALASSETATTRIBUTES";
    let Some(aa_ent) = s.ent("AdditionalAssetAttributes") else {
        return Ok(out);
    };
    if !s.has("ZKEYWORD", "Z_PK") || !s.has("ZKEYWORD", "ZTITLE") || !s.has(AA, "Z_PK") {
        return Ok(out);
    }
    let table = format!("Z_{aa_ent}KEYWORDS");
    let attr_col = s.join_col(
        &table,
        Some(format!("Z_{aa_ent}ASSETATTRIBUTES")),
        "ASSETATTRIBUTES",
    );
    let kw_col = s.join_col(
        &table,
        s.ent("Keyword").map(|e| format!("Z_{e}KEYWORDS")),
        "KEYWORDS",
    );
    let (Some(attr_col), Some(kw_col)) = (attr_col, kw_col) else {
        return Ok(out);
    };
    let (asset_expr, asset_join) = if s.has(AA, "ZASSET") {
        ("aa.ZASSET", String::new())
    } else if s.has("ZASSET", "ZADDITIONALATTRIBUTES") {
        (
            "a.Z_PK",
            "JOIN ZASSET a ON a.ZADDITIONALATTRIBUTES = aa.Z_PK".to_owned(),
        )
    } else {
        return Ok(out);
    };
    let sql = format!(
        "SELECT {asset_expr}, k.ZTITLE FROM {} j \
         JOIN ZADDITIONALASSETATTRIBUTES aa ON aa.Z_PK = j.{} \
         {asset_join} \
         JOIN ZKEYWORD k ON k.Z_PK = j.{}",
        quote_ident(&table),
        quote_ident(&attr_col),
        quote_ident(&kw_col)
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut q = stmt.query([])?;
    while let Some(r) = q.next()? {
        if let (Some(asset), Some(title)) = (v_i64(r.get_ref(0)?), v_str(r.get_ref(1)?)) {
            out.entry(asset).or_default().push(title);
        }
    }
    for list in out.values_mut() {
        list.sort();
        list.dedup();
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------------------------

fn read_assets(
    conn: &Connection,
    s: &Schema,
    originals: &Path,
    exists: &dyn Fn(&Path) -> bool,
    keywords: &mut HashMap<i64, Vec<String>>,
    memberships: &mut HashMap<i64, Vec<String>>,
) -> Result<Vec<ApplePhoto>, ReadError> {
    const A: &str = "ZASSET";
    const AA: &str = "ZADDITIONALASSETATTRIBUTES";
    const D: &str = "ZASSETDESCRIPTION";
    const E: &str = "ZEXTENDEDATTRIBUTES";

    let mut joins = String::new();
    let aa_joined = if s.has(AA, "Z_PK") && s.has(AA, "ZASSET") {
        joins.push_str(" LEFT JOIN ZADDITIONALASSETATTRIBUTES aa ON aa.ZASSET = a.Z_PK");
        true
    } else if s.has(AA, "Z_PK") && s.has(A, "ZADDITIONALATTRIBUTES") {
        joins.push_str(
            " LEFT JOIN ZADDITIONALASSETATTRIBUTES aa ON aa.Z_PK = a.ZADDITIONALATTRIBUTES",
        );
        true
    } else {
        false
    };
    let d_joined = if aa_joined && s.has(D, "ZLONGDESCRIPTION") {
        if s.has(D, "ZASSETATTRIBUTES") {
            joins.push_str(" LEFT JOIN ZASSETDESCRIPTION d ON d.ZASSETATTRIBUTES = aa.Z_PK");
            true
        } else if s.has(D, "Z_PK") && s.has(AA, "ZASSETDESCRIPTION") {
            joins.push_str(" LEFT JOIN ZASSETDESCRIPTION d ON d.Z_PK = aa.ZASSETDESCRIPTION");
            true
        } else {
            false
        }
    } else {
        false
    };
    let e_joined = if s.has(E, "Z_PK") && s.has(E, "ZASSET") {
        joins.push_str(" LEFT JOIN ZEXTENDEDATTRIBUTES e ON e.ZASSET = a.Z_PK");
        true
    } else if s.has(E, "Z_PK") && s.has(A, "ZEXTENDEDATTRIBUTES") {
        joins.push_str(" LEFT JOIN ZEXTENDEDATTRIBUTES e ON e.Z_PK = a.ZEXTENDEDATTRIBUTES");
        true
    } else {
        false
    };
    let aa = |c: &str| {
        if aa_joined {
            s.sel("aa", AA, c)
        } else {
            "NULL".into()
        }
    };
    let d = |c: &str| {
        if d_joined {
            s.sel("d", D, c)
        } else {
            "NULL".into()
        }
    };
    let e = |c: &str| {
        if e_joined {
            s.sel("e", E, c)
        } else {
            "NULL".into()
        }
    };
    let a = |c: &str| s.sel("a", A, c);

    // Column order must match the indices read below.
    let fields = [
        a("Z_PK"),                   // 0
        a("ZUUID"),                  // 1
        a("ZKIND"),                  // 2
        a("ZDIRECTORY"),             // 3
        a("ZFILENAME"),              // 4
        a("ZDATECREATED"),           // 5
        a("ZWIDTH"),                 // 6
        a("ZHEIGHT"),                // 7
        a("ZFAVORITE"),              // 8
        a("ZHIDDEN"),                // 9
        a("ZLATITUDE"),              // 10
        a("ZLONGITUDE"),             // 11
        a("ZUNIFORMTYPEIDENTIFIER"), // 12
        aa("ZORIGINALFILENAME"),     // 13
        aa("ZTITLE"),                // 14
        aa("ZTIMEZONEOFFSET"),       // 15
        d("ZLONGDESCRIPTION"),       // 16
        e("ZISO"),                   // 17
        e("ZAPERTURE"),              // 18
        e("ZSHUTTERSPEED"),          // 19
        e("ZFOCALLENGTH"),           // 20
        e("ZLENSMODEL"),             // 21
        e("ZCAMERAMAKE"),            // 22
        e("ZCAMERAMODEL"),           // 23
        e("ZTIMEZONEOFFSET"),        // 24
        e("ZTIMEZONENAME"),          // 25
    ];
    let mut filters = vec!["a.ZKIND IN (0, 1)".to_owned()];
    if s.has(A, "ZTRASHEDSTATE") {
        filters.push("COALESCE(a.ZTRASHEDSTATE, 0) = 0".into());
    }
    if s.has(A, "ZSAVEDASSETTYPE") {
        filters.push(format!(
            "COALESCE(a.ZSAVEDASSETTYPE, 0) <> {SAVED_TYPE_CLOUD_SHARED}"
        ));
    }
    let sql = format!(
        "SELECT {} FROM ZASSET a{joins} WHERE {} ORDER BY a.Z_PK",
        fields.join(", "),
        filters.join(" AND ")
    );

    let mut photos = Vec::new();
    let mut last_pk = None;
    let mut stmt = conn.prepare(&sql)?;
    let mut q = stmt.query([])?;
    while let Some(r) = q.next()? {
        let Some(pk) = v_i64(r.get_ref(0)?) else {
            continue;
        };
        if last_pk == Some(pk) {
            continue; // a to-one join unexpectedly matched twice; keep the first row
        }
        last_pk = Some(pk);
        let Some(uuid) = v_str(r.get_ref(1)?) else {
            continue;
        };
        let kind = if v_i64(r.get_ref(2)?) == Some(1) {
            MediaKind::Video
        } else {
            MediaKind::Photo
        };
        let directory = v_str(r.get_ref(3)?);
        let filename = v_str(r.get_ref(4)?);

        let (original, available) = match (&directory, &filename) {
            // Absolute directories are referenced (not copied-in) files; unsupported.
            (Some(dir), Some(name)) if !dir.starts_with('/') && !dir.contains("..") => {
                let path = originals.join(dir).join(name);
                let ok = exists(&path);
                (path, ok)
            }
            _ => (originals.join(filename.as_deref().unwrap_or(&uuid)), false),
        };

        let created = v_f64(r.get_ref(5)?)
            .map(|secs| (secs + CORE_DATA_EPOCH).floor() as i64)
            .unwrap_or(0);
        let dim = |v: Option<i64>| v.and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
        let lat = v_f64(r.get_ref(10)?);
        let lon = v_f64(r.get_ref(11)?);
        let location = match (lat, lon) {
            (Some(lat), Some(lon))
                if lat != -180.0
                    && lon != -180.0
                    && (-90.0..=90.0).contains(&lat)
                    && (-180.0..=180.0).contains(&lon) =>
            {
                Some((lat, lon))
            }
            _ => None,
        };
        let tz_ext_known = v_str(r.get_ref(25)?).is_some();
        let tz_ext = v_i64(r.get_ref(24)?).filter(|_| tz_ext_known);
        let timezone_offset = v_i64(r.get_ref(15)?)
            .or(tz_ext)
            .and_then(|x| i32::try_from(x).ok());

        photos.push(ApplePhoto {
            original_filename: v_str(r.get_ref(13)?)
                .or_else(|| filename.clone())
                .unwrap_or_else(|| uuid.clone()),
            uuid,
            kind,
            original,
            available,
            uti: v_str(r.get_ref(12)?),
            created,
            timezone_offset,
            width: dim(v_i64(r.get_ref(6)?)),
            height: dim(v_i64(r.get_ref(7)?)),
            favorite: v_i64(r.get_ref(8)?).unwrap_or(0) != 0,
            hidden: v_i64(r.get_ref(9)?).unwrap_or(0) != 0,
            title: v_str(r.get_ref(14)?),
            caption: v_str(r.get_ref(16)?),
            keywords: keywords.remove(&pk).unwrap_or_default(),
            location,
            iso: positive(v_f64(r.get_ref(17)?)),
            aperture: positive(v_f64(r.get_ref(18)?)),
            shutter_speed: positive(v_f64(r.get_ref(19)?)),
            focal_length: positive(v_f64(r.get_ref(20)?)),
            lens_model: v_str(r.get_ref(21)?),
            camera_make: v_str(r.get_ref(22)?),
            camera_model: v_str(r.get_ref(23)?),
            albums: memberships.remove(&pk).unwrap_or_default(),
        });
    }
    Ok(photos)
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Temp dir for fixtures (std-only so the module stays drop-in).
    fn fixture_dir(tag: &str) -> TempCopy {
        let t = TempCopy::create().unwrap();
        let p = t.path().join(tag);
        std::fs::create_dir(&p).unwrap();
        t
    }

    /// Builds a fake library with deliberately non-standard entity numbers to prove that
    /// they are discovered rather than hard-coded:
    /// Asset=5, Album=7, AdditionalAssetAttributes=2, Keyword=9.
    fn build_fixture(lib: &Path) {
        std::fs::create_dir_all(lib.join("database")).unwrap();
        std::fs::create_dir_all(lib.join("originals/A")).unwrap();
        std::fs::write(lib.join("originals/A/P1.heic"), b"fake").unwrap();
        // Also present on disk but trashed / shared; must not appear.
        std::fs::write(lib.join("originals/A/T1.jpg"), b"fake").unwrap();

        let c = Connection::open(lib.join("database/Photos.sqlite")).unwrap();
        c.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER PRIMARY KEY, Z_NAME VARCHAR, Z_SUPER INTEGER, Z_MAX INTEGER);
            INSERT INTO Z_PRIMARYKEY VALUES (2,'AdditionalAssetAttributes',0,0),(5,'Asset',0,0),
                (6,'GenericAlbum',0,0),(7,'Album',6,0),(8,'Folder',6,0),(9,'Keyword',0,0);
            CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZDIRECTORY VARCHAR,
                ZFILENAME VARCHAR, ZKIND INTEGER, ZDATECREATED TIMESTAMP, ZWIDTH INTEGER, ZHEIGHT INTEGER,
                ZFAVORITE INTEGER, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER, ZSAVEDASSETTYPE INTEGER,
                ZLATITUDE FLOAT, ZLONGITUDE FLOAT, ZUNIFORMTYPEIDENTIFIER VARCHAR);
            INSERT INTO ZASSET VALUES
                (1,5,'P1','A','P1.heic',0,0.0,4032,3024,1,0,0,6,40.5,-74.25,'public.heic'),
                (2,5,'V1','B','V1.mov',1,86400.75,1920,1080,0,1,0,6,-180.0,-180.0,'com.apple.quicktime-movie'),
                (3,5,'T1','A','T1.jpg',0,0.0,10,10,0,0,1,6,-180.0,-180.0,'public.jpeg'),
                (4,5,'S1','123/SHARED','S1.jpg',0,0.0,10,10,0,0,0,4,-180.0,-180.0,'public.jpeg');
            CREATE TABLE ZASSETDESCRIPTION (Z_PK INTEGER PRIMARY KEY, ZASSETATTRIBUTES INTEGER, ZLONGDESCRIPTION VARCHAR);
            INSERT INTO ZASSETDESCRIPTION VALUES (30, 10, 'A caption');
            CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER,
                ZASSETDESCRIPTION INTEGER, ZORIGINALFILENAME VARCHAR, ZTITLE VARCHAR, ZTIMEZONEOFFSET INTEGER);
            INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES (10,1,30,'IMG_0001.HEIC','Sunset',-18000),
                (12,3,NULL,'trashed.jpg',NULL,NULL);
            CREATE TABLE ZEXTENDEDATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER, ZISO INTEGER,
                ZAPERTURE FLOAT, ZSHUTTERSPEED FLOAT, ZFOCALLENGTH FLOAT, ZLENSMODEL VARCHAR,
                ZCAMERAMAKE VARCHAR, ZCAMERAMODEL VARCHAR, ZTIMEZONEOFFSET INTEGER, ZTIMEZONENAME VARCHAR);
            INSERT INTO ZEXTENDEDATTRIBUTES VALUES (20,1,100,1.78,0.008,6.86,'Main Camera','Apple','iPhone',0,'GMT'),
                (21,2,NULL,NULL,NULL,NULL,'',NULL,NULL,7200,'GMT+0200');
            CREATE TABLE ZKEYWORD (Z_PK INTEGER PRIMARY KEY, ZTITLE VARCHAR);
            INSERT INTO ZKEYWORD VALUES (40,'family'),(41,'beach'),(42,'unused');
            CREATE TABLE Z_2KEYWORDS (Z_2ASSETATTRIBUTES INTEGER, Z_9KEYWORDS INTEGER);
            INSERT INTO Z_2KEYWORDS VALUES (10,40),(10,41),(12,42);
            CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZTITLE VARCHAR,
                ZKIND INTEGER, ZTRASHEDSTATE INTEGER, ZPARENTFOLDER INTEGER);
            INSERT INTO ZGENERICALBUM VALUES
                (50,8,'ROOT',NULL,3999,0,NULL),
                (51,8,'F-TRIPS','Trips',4000,0,50),
                (52,8,'F-2026','2026',4000,0,51),
                (53,7,'AL-BEACH','Beach',2,0,52),
                (54,7,'AL-TOP','Top',2,0,50),
                (55,7,'AL-TRASHED','Gone',2,1,50),
                (56,7,'AL-SMART','Smart',1507,0,50),
                (57,8,'F-DELETED','Old',4000,1,50),
                (58,7,'AL-IN-DELETED','Inside',2,0,57);
            CREATE TABLE Z_7ASSETS (Z_7ALBUMS INTEGER, Z_5ASSETS INTEGER, Z_FOK_5ASSETS INTEGER);
            INSERT INTO Z_7ASSETS VALUES (53,1,1),(54,1,2),(54,2,3),(55,1,4),(56,2,5),(58,2,6),(54,3,7);
            "#,
        )
        .unwrap();
        // Keep the connection open while the test reads so a -wal file exists, like a live library.
        std::mem::forget(c);
    }

    /// A library read from its bytes, as a page reads one, is the library read where it
    /// lies: the same photos and albums, and what was last written (still in the journal)
    /// among them.
    #[test]
    fn a_library_read_from_its_bytes_is_the_library_read_in_place() {
        let tmp = fixture_dir("bytes");
        let lib = std::path::absolute(tmp.path().join("bytes/Test.photoslibrary")).unwrap();
        build_fixture(&lib);
        let in_place = read_library(&lib).unwrap();
        let database = std::fs::read(lib.join("database/Photos.sqlite")).unwrap();
        let journal = std::fs::read(lib.join("database/Photos.sqlite-wal")).unwrap();
        assert!(!journal.is_empty(), "the fixture's rows are in its journal");
        let there = |original: &Path| original.strip_prefix(lib.join("originals")).is_ok_and(|inside| inside == Path::new("A/P1.heic"));
        let from_bytes = read_bytes(&lib, database, &journal, &there).unwrap();
        let told = |contents: &LibraryContents| {
            let photos: Vec<_> = contents.photos.iter().map(|p| (p.uuid.clone(), p.original.clone(), p.available, p.keywords.clone(), p.albums.clone(), p.title.clone())).collect();
            let mut albums: Vec<_> = contents.albums.iter().map(|a| (a.uuid.clone(), a.title.clone(), a.folders.clone())).collect();
            albums.sort();
            (photos, albums)
        };
        assert_eq!(told(&from_bytes), told(&in_place));
        assert_eq!(from_bytes.photos.len(), 2);
        // Sent as text, as a page's worker sends it, it is all still there.
        let sent = LibraryContents::from_json(&in_place.to_json()).expect("what was written is read");
        assert_eq!(format!("{sent:?}"), format!("{in_place:?}"));
        assert!(LibraryContents::from_json("{}").is_none());
    }

    #[test]
    fn reads_synthetic_fixture() {
        let tmp = fixture_dir("lib");
        let lib = tmp.path().join("lib/Test.photoslibrary");
        build_fixture(&lib);
        let db_before = std::fs::read(lib.join("database/Photos.sqlite")).unwrap();

        let contents = read_library(&lib).unwrap();

        // Library untouched.
        assert_eq!(
            std::fs::read(lib.join("database/Photos.sqlite")).unwrap(),
            db_before
        );

        // Albums: only non-trashed user albums, with folder path from the root.
        let mut albums: Vec<_> = contents
            .albums
            .iter()
            .map(|a| (a.uuid.as_str(), a))
            .collect();
        albums.sort_by_key(|(u, _)| *u);
        assert_eq!(
            albums.iter().map(|(u, _)| *u).collect::<Vec<_>>(),
            ["AL-BEACH", "AL-TOP"]
        );
        let beach = albums[0].1;
        assert_eq!(beach.title, "Beach");
        assert_eq!(beach.folders, ["Trips", "2026"]);
        assert!(albums[1].1.folders.is_empty());

        // Assets: trashed (T1) and shared-album (S1) excluded.
        let uuids: Vec<_> = contents.photos.iter().map(|p| p.uuid.as_str()).collect();
        assert_eq!(uuids, ["P1", "V1"]);

        let p = &contents.photos[0];
        assert_eq!(p.kind, MediaKind::Photo);
        assert_eq!(
            p.original,
            std::path::absolute(&lib)
                .unwrap()
                .join("originals/A/P1.heic")
        );
        assert!(p.available);
        assert_eq!(p.original_filename, "IMG_0001.HEIC");
        assert_eq!(p.uti.as_deref(), Some("public.heic"));
        assert_eq!(p.created, 978_307_200);
        assert_eq!(p.timezone_offset, Some(-18000));
        assert_eq!((p.width, p.height), (4032, 3024));
        assert!(p.favorite && !p.hidden);
        assert_eq!(p.title.as_deref(), Some("Sunset"));
        assert_eq!(p.caption.as_deref(), Some("A caption"));
        assert_eq!(p.keywords, ["beach", "family"]);
        assert_eq!(p.location, Some((40.5, -74.25)));
        assert_eq!(p.iso, Some(100.0));
        assert_eq!(p.aperture, Some(1.78));
        assert_eq!(p.shutter_speed, Some(0.008));
        assert_eq!(p.focal_length, Some(6.86));
        assert_eq!(p.lens_model.as_deref(), Some("Main Camera"));
        assert_eq!(p.camera_make.as_deref(), Some("Apple"));
        assert_eq!(p.camera_model.as_deref(), Some("iPhone"));
        assert_eq!(p.albums, ["AL-BEACH", "AL-TOP"]);

        let v = &contents.photos[1];
        assert_eq!(v.kind, MediaKind::Video);
        assert!(!v.available, "original not on disk");
        assert!(v.original.ends_with("originals/B/V1.mov"));
        assert_eq!(v.original_filename, "V1.mov", "falls back to ZFILENAME");
        assert_eq!(v.created, 978_307_200 + 86_400);
        assert_eq!(
            v.timezone_offset,
            Some(7200),
            "falls back to extended attributes"
        );
        assert!(v.hidden && !v.favorite);
        assert_eq!(v.location, None, "-180 sentinel means no location");
        assert_eq!(v.title, None);
        assert_eq!(v.caption, None);
        assert!(v.keywords.is_empty());
        assert_eq!(
            (v.iso, v.aperture, v.lens_model.as_deref()),
            (None, None, None)
        );
        assert_eq!(
            v.albums,
            ["AL-TOP"],
            "trashed/smart/deleted-folder albums are ignored"
        );
    }

    #[test]
    fn degrades_without_optional_tables() {
        let tmp = fixture_dir("lib");
        let lib = tmp.path().join("lib/Min.photoslibrary");
        std::fs::create_dir_all(lib.join("database")).unwrap();
        std::fs::create_dir_all(lib.join("originals")).unwrap();
        let c = Connection::open(lib.join("database/Photos.sqlite")).unwrap();
        c.execute_batch(
            "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZUUID VARCHAR, ZKIND INTEGER,
                 ZDIRECTORY VARCHAR, ZFILENAME VARCHAR);
             INSERT INTO ZASSET VALUES (1,'U1',0,'0','x.jpg');",
        )
        .unwrap();
        drop(c);
        let contents = read_library(&lib).unwrap();
        assert_eq!(contents.photos.len(), 1);
        assert!(contents.albums.is_empty());
        let p = &contents.photos[0];
        assert!(p.keywords.is_empty() && p.albums.is_empty() && p.location.is_none());
        assert_eq!(p.original_filename, "x.jpg");
    }

    #[test]
    fn missing_database_is_not_a_library() {
        let tmp = fixture_dir("empty.photoslibrary");
        let lib = tmp.path().join("empty.photoslibrary");
        assert!(matches!(read_library(&lib), Err(ReadError::NotALibrary(_))));
        std::fs::create_dir(lib.join("database")).unwrap();
        assert!(matches!(read_library(&lib), Err(ReadError::NotALibrary(_))));
        assert!(matches!(
            read_library(&tmp.path().join("does-not-exist")),
            Err(ReadError::NotALibrary(_))
        ));
    }

    /// Reads the real library; prints aggregate counts only (no personal content).
    #[test]
    #[ignore]
    fn reads_real_default_library() {
        let Some(lib) = default_library() else {
            println!("no default Photos library found");
            return;
        };
        let db = lib.join("database/Photos.sqlite");
        let wal = lib.join("database/Photos.sqlite-wal");
        let before = (file_stamp(&db), file_stamp(&wal));

        let start = std::time::Instant::now();
        let contents = match read_library(&lib) {
            Ok(c) => c,
            Err(e) => panic!("read failed: {e}"),
        };
        let elapsed = start.elapsed();
        let after = (file_stamp(&db), file_stamp(&wal));

        let ps = &contents.photos;
        let count = |f: &dyn Fn(&ApplePhoto) -> bool| ps.iter().filter(|p| f(p)).count();
        println!("total assets:          {}", ps.len());
        println!(
            "photos:                {}",
            count(&|p| p.kind == MediaKind::Photo)
        );
        println!(
            "videos:                {}",
            count(&|p| p.kind == MediaKind::Video)
        );
        println!("hidden:                {}", count(&|p| p.hidden));
        println!("favorites:             {}", count(&|p| p.favorite));
        println!("available on disk:     {}", count(&|p| p.available));
        println!(
            "with keywords:         {}",
            count(&|p| !p.keywords.is_empty())
        );
        println!("with captions:         {}", count(&|p| p.caption.is_some()));
        println!("with titles:           {}", count(&|p| p.title.is_some()));
        println!(
            "with location:         {}",
            count(&|p| p.location.is_some())
        );
        println!(
            "with camera model:     {}",
            count(&|p| p.camera_model.is_some())
        );
        println!(
            "with timezone:         {}",
            count(&|p| p.timezone_offset.is_some())
        );
        println!("albums:                {}", contents.albums.len());
        println!(
            "albums in folders:     {}",
            contents
                .albums
                .iter()
                .filter(|a| !a.folders.is_empty())
                .count()
        );
        println!(
            "in at least one album: {}",
            count(&|p| !p.albums.is_empty())
        );
        println!("elapsed:               {elapsed:?}");
        println!(
            "Photos.sqlite + WAL size/mtime unchanged: {}",
            before == after
        );
        assert!(!ps.is_empty());

        // The temp copy must be gone.
        let leftovers = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with(&format!("laika-photos-{}-", std::process::id()))
                    && e.path().join("Photos.sqlite").exists()
            })
            .count();
        assert_eq!(leftovers, 0);
    }
}
