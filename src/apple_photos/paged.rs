//! A database SQLite reads a piece at a time, from wherever its bytes are.
//!
//! SQLite asks whatever keeps its files for the bytes at some place in a file, and that is
//! all it asks of a database it only reads. Here that keeper (a VFS, in SQLite's words) has
//! one database in it, whose bytes come from a function: in a page's worker, one that reads
//! the library's `Photos.sqlite` where it lies on the Mac's disk. The journal beside the
//! database is laid over it ([`Folded`]), so SQLite sees one finished database and looks for
//! no journal. Nothing is ever written.
//!
//! What was read is kept, in blocks, for the next asking of the same place: SQLite reads a
//! page at a time and each asking of the browser has a cost of its own.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::CStr;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use sqlite_wasm_rs::WasmOsCallback;
use sqlite_wasm_rs::utils::{MemChunksFile, OsCallback, SQLiteIoMethods, SQLiteVfs, SQLiteVfsFile, VfsAppData, VfsError, VfsFile, VfsResult, VfsStore, ffi, register_vfs, registered_vfs};

use super::journal::Folded;

/// Reads bytes of the database's own file at a place in it. False if they couldn't be read.
pub type Read = Box<dyn Fn(usize, &mut [u8]) -> bool>;

const KEEPER: &CStr = c"laika-paged";
const DATABASE: &str = "photos.sqlite";

/// The database is read from its file this much at a time, and this many such blocks are
/// kept (12 MB of them).
const BLOCK: usize = 256 * 1024;
const KEPT: usize = 48;

/// The last blocks read of the database's file.
struct Blocks {
    size: usize,
    read: Read,
    kept: HashMap<usize, Vec<u8>>,
    order: VecDeque<usize>,
}

impl Blocks {
    fn read(&mut self, offset: usize, buf: &mut [u8]) -> bool {
        let mut at = offset;
        let end = offset + buf.len();
        while at < end {
            let number = at / BLOCK;
            let start = number * BLOCK;
            if !self.kept.contains_key(&number) {
                let mut block = vec![0; BLOCK.min(self.size.saturating_sub(start))];
                if block.is_empty() || !(self.read)(start, &mut block) {
                    return false;
                }
                if self.order.len() >= KEPT
                    && let Some(oldest) = self.order.pop_front()
                {
                    self.kept.remove(&oldest);
                }
                self.kept.insert(number, block);
                self.order.push_back(number);
            }
            let block = &self.kept[&number];
            let upto = end.min(start + block.len());
            if upto <= at {
                return false;
            }
            buf[at - offset..upto - offset].copy_from_slice(&block[at - start..upto - start]);
            at = upto;
        }
        true
    }
}

enum File {
    /// The database.
    Paged { folded: Folded, blocks: RefCell<Blocks> },
    /// Something SQLite made for itself while reading (a sort that outgrew memory).
    Passing(MemChunksFile),
}

fn read_only<T>() -> VfsResult<T> {
    Err(VfsError::new(ffi::SQLITE_READONLY, "the Photos database is only read".into()))
}

impl VfsFile for File {
    fn read(&self, buf: &mut [u8], offset: usize) -> VfsResult<bool> {
        match self {
            File::Paged { folded, blocks } => Ok(folded.read(offset, buf, &mut |from, into| blocks.borrow_mut().read(from, into))),
            File::Passing(file) => file.read(buf, offset),
        }
    }

    fn write(&mut self, buf: &[u8], offset: usize) -> VfsResult<()> {
        match self {
            File::Paged { .. } => read_only(),
            File::Passing(file) => file.write(buf, offset),
        }
    }

    fn truncate(&mut self, size: usize) -> VfsResult<()> {
        match self {
            File::Paged { .. } => read_only(),
            File::Passing(file) => file.truncate(size),
        }
    }

    fn flush(&mut self) -> VfsResult<()> {
        Ok(())
    }

    fn size(&self) -> VfsResult<usize> {
        match self {
            File::Paged { folded, .. } => Ok(folded.size()),
            File::Passing(file) => file.size(),
        }
    }
}

type Files = RefCell<HashMap<String, File>>;

struct Store;

impl Store {
    fn missing<T>(name: &str) -> VfsResult<T> {
        Err(VfsError::new(ffi::SQLITE_IOERR, format!("{name} not found")))
    }
}

impl VfsStore<File, Files> for Store {
    fn add_file(vfs: *mut ffi::sqlite3_vfs, file: &str, _flags: i32) -> VfsResult<()> {
        // SAFETY: the keeper was registered with `Files` as what it keeps.
        let files = unsafe { Self::app_data(vfs) };
        files.borrow_mut().insert(file.into(), File::Passing(MemChunksFile::default()));
        Ok(())
    }

    fn contains_file(vfs: *mut ffi::sqlite3_vfs, file: &str) -> VfsResult<bool> {
        // SAFETY: as above.
        let files = unsafe { Self::app_data(vfs) };
        Ok(files.borrow().contains_key(file))
    }

    fn delete_file(vfs: *mut ffi::sqlite3_vfs, file: &str) -> VfsResult<()> {
        // SAFETY: as above.
        let files = unsafe { Self::app_data(vfs) };
        match files.borrow_mut().remove(file) {
            Some(_) => Ok(()),
            None => Self::missing(file),
        }
    }

    fn with_file<F: Fn(&File) -> VfsResult<i32>>(vfs_file: &SQLiteVfsFile, f: F) -> VfsResult<i32> {
        // SAFETY: the name is the one this keeper gave the file when it was opened.
        let name = unsafe { vfs_file.name() };
        // SAFETY: as above.
        let files = unsafe { Self::app_data(vfs_file.vfs) };
        match files.borrow().get(&*name) {
            Some(file) => f(file),
            None => Self::missing(name),
        }
    }

    fn with_file_mut<F: Fn(&mut File) -> VfsResult<i32>>(vfs_file: &SQLiteVfsFile, f: F) -> VfsResult<i32> {
        // SAFETY: as in `with_file`.
        let name = unsafe { vfs_file.name() };
        // SAFETY: as above.
        let files = unsafe { Self::app_data(vfs_file.vfs) };
        match files.borrow_mut().get_mut(&*name) {
            Some(file) => f(file),
            None => Self::missing(name),
        }
    }
}

struct Io;

impl SQLiteIoMethods for Io {
    type File = File;
    type AppData = Files;
    type Store = Store;

    const VERSION: std::ffi::c_int = 1;
}

struct Keeper;

impl SQLiteVfs<Io> for Keeper {
    const VERSION: std::ffi::c_int = 1;

    fn sleep(dur: Duration) {
        WasmOsCallback::sleep(dur);
    }

    fn random(buf: &mut [u8]) {
        WasmOsCallback::random(buf);
    }

    fn epoch_timestamp_in_ms() -> i64 {
        WasmOsCallback::epoch_timestamp_in_ms()
    }
}

/// The keeper's files, with the keeper made known to SQLite the first time.
fn files() -> Result<&'static VfsAppData<Files>, String> {
    let name = KEEPER.to_str().unwrap_or_default();
    let known = registered_vfs(name).map_err(|error| format!("{error:?}"))?;
    let keeper = match known {
        Some(keeper) => keeper,
        None => register_vfs::<Io, Keeper>(name, RefCell::new(HashMap::new()), false).map_err(|error| format!("{error:?}"))?,
    };
    // SAFETY: the keeper is this one, registered just above or earlier, with `Files`.
    Ok(unsafe { Store::app_data(keeper) })
}

/// Open the database of `size` bytes that `read` reads, with `folded` (its journal) laid
/// over it. [`close`] it when the connection has gone.
pub fn open(folded: Folded, size: usize, read: Read) -> Result<Connection, String> {
    let blocks = RefCell::new(Blocks { size, read, kept: HashMap::new(), order: VecDeque::new() });
    files()?.borrow_mut().insert(DATABASE.into(), File::Paged { folded, blocks });
    Connection::open_with_flags_and_vfs(DATABASE, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX, KEEPER).map_err(|error| error.to_string())
}

/// Let go of the database, and of what was kept of it.
pub fn close() {
    if let Ok(files) = files() {
        files.borrow_mut().clear();
    }
}
