//! A database and its write-ahead journal, made into one.
//!
//! Photos keeps its database in SQLite's WAL mode: what was written last is in a journal
//! beside the database (`Photos.sqlite-wal`), and gets into the database itself only now
//! and then. On a Mac the two are copied and SQLite reads them together. A page has no files
//! to put them in, only their bytes, and SQLite opens a database from bytes without its
//! journal. So the journal is folded in here first: each page the journal holds, as it was
//! at the journal's last finished transaction, goes over the database's own.
//!
//! The journal's layout is SQLite's (<https://www.sqlite.org/fileformat2.html#walformat>): a
//! 32-byte header, then frames, each a 24-byte header and one page. A frame counts if its
//! salts are the header's and its checksum, which runs on from the frame before, is right.
//! Frames after the last one that finishes a transaction are of a transaction that never
//! finished (or of an older journal the file wasn't cut back from), and are left out.

use std::collections::HashMap;

const HEADER: usize = 32;
const FRAME: usize = 24;

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// SQLite's journal checksum over `bytes` (a whole number of 8-byte pairs), going on from
/// `sum`. The journal's magic number says which way round its words are.
fn checksum(big_endian: bool, bytes: &[u8], mut sum: (u32, u32)) -> (u32, u32) {
    let read = |at: usize| {
        let four = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        if big_endian { u32::from_be_bytes(four) } else { u32::from_le_bytes(four) }
    };
    for at in (0..bytes.len() / 8 * 8).step_by(8) {
        sum.0 = sum.0.wrapping_add(read(at)).wrapping_add(sum.1);
        sum.1 = sum.1.wrapping_add(read(at + 4)).wrapping_add(sum.0);
    }
    sum
}

/// A database as it is with its journal folded in, without the database being here: only
/// the pages the journal has are held, and every other is read where the database lies.
/// SQLite reads a library's database through this a page at a time, in a page that could
/// not hold the whole of it for long.
pub struct Folded {
    /// The size of a page, and how many the database has once the journal is in (0 when
    /// the journal brings nothing, and the database is as its own file has it).
    page: usize,
    pages: usize,
    /// The database file's own size.
    own: usize,
    /// The journal's pages, by their number (from 1), each as its last finished
    /// transaction left it.
    over: HashMap<usize, Vec<u8>>,
}

impl Folded {
    /// `head` is the database's first 100 bytes and `own` its size. A journal that is
    /// empty, or isn't one, or belongs to pages of another size, brings nothing.
    pub fn new(head: &[u8], own: usize, journal: &[u8]) -> Self {
        let (page, pages, over) = frames(head, journal).unwrap_or_default();
        Folded { page, pages, own, over }
    }

    /// How many pages the journal brings.
    pub fn brought(&self) -> usize {
        self.over.len()
    }

    /// The database's size with the journal in.
    pub fn size(&self) -> usize {
        if self.over.is_empty() { self.own } else { self.pages * self.page }
    }

    /// Read `buf.len()` bytes at `offset`. `base` reads from the database's own file. False
    /// when there weren't that many bytes there (what is missing is zeros, as SQLite wants).
    pub fn read(&self, offset: usize, buf: &mut [u8], base: &mut dyn FnMut(usize, &mut [u8]) -> bool) -> bool {
        let size = self.size();
        let end = (offset + buf.len()).min(size);
        let whole = end == offset + buf.len();
        buf.fill(0);
        if offset >= end {
            return whole;
        }
        let mut read = true;
        // From the file's own bytes, as far as it has them.
        let mut own = |from: usize, into: &mut [u8]| {
            let have = self.own.saturating_sub(from).min(into.len());
            have == 0 || base(from, &mut into[..have])
        };
        if self.over.is_empty() {
            read = own(offset, &mut buf[..end - offset]);
        } else {
            let mut at = offset;
            while at < end {
                let number = at / self.page + 1;
                let upto = (number * self.page).min(end);
                let into = &mut buf[at - offset..upto - offset];
                match self.over.get(&number) {
                    Some(page) => into.copy_from_slice(&page[at % self.page..at % self.page + into.len()]),
                    None => read &= own(at, into),
                }
                at = upto;
            }
        }
        // Bytes 18 and 19 of a database say how it is written and read: 2 is with a journal
        // beside it, 1 without. And 28 to 31 are its own count of its pages, believed when
        // the two counters at 24 and 92 agree, as they do in what a finished transaction left.
        let mut put = |at: usize, byte: u8| {
            if (offset..end).contains(&at) {
                buf[at - offset] = byte;
            }
        };
        if size >= 100 {
            put(18, 1);
            put(19, 1);
            if !self.over.is_empty() {
                for (at, byte) in (28..32).zip((self.pages as u32).to_be_bytes()) {
                    put(at, byte);
                }
            }
        }
        read && whole
    }
}

/// Fold `journal` into `database`, and mark the database as one with no journal to look
/// for, so that it can be opened from its bytes alone. How many pages were brought over is
/// returned.
pub fn fold(database: &mut Vec<u8>, journal: &[u8]) -> usize {
    if database.len() < 100 {
        return 0;
    }
    let folded = Folded::new(&database[..100], database.len(), journal);
    let mut whole = vec![0; folded.size()];
    folded.read(0, &mut whole, &mut |from, into| {
        into.copy_from_slice(&database[from..from + into.len()]);
        true
    });
    *database = whole;
    folded.brought()
}

/// The journal's pages as at its last finished transaction, with the size of a page and how
/// many pages the database then has.
fn frames(head: &[u8], journal: &[u8]) -> Option<(usize, usize, HashMap<usize, Vec<u8>>)> {
    if journal.len() < HEADER || head.len() < 100 {
        return None;
    }
    let big_endian = match word(journal, 0) {
        0x377f_0683 => true,
        0x377f_0682 => false,
        _ => return None,
    };
    let page = word(journal, 8) as usize;
    let own = match (head[16], head[17]) {
        (0, 1) => 65536,
        (high, low) => usize::from(high) << 8 | usize::from(low),
    };
    if page != own || page < 512 {
        return None;
    }
    let salts = &journal[16..24];
    let mut sum = checksum(big_endian, &journal[..24], (0, 0));
    if (word(journal, 24), word(journal, 28)) != sum {
        return None;
    }

    // Every frame that counts, and how far the last finished transaction goes.
    let mut found = Vec::new();
    let (mut finished, mut size) = (0, None);
    let mut at = HEADER;
    while at + FRAME + page <= journal.len() {
        let header = &journal[at..at + FRAME];
        let content = &journal[at + FRAME..at + FRAME + page];
        if &header[8..16] != salts {
            break;
        }
        sum = checksum(big_endian, content, checksum(big_endian, &header[..8], sum));
        if (word(header, 16), word(header, 20)) != sum {
            break;
        }
        found.push((word(header, 0) as usize, at + FRAME));
        // A frame that finishes a transaction says how many pages the database then has.
        let pages = word(header, 4) as usize;
        if pages != 0 {
            (finished, size) = (found.len(), Some(pages));
        }
        at += FRAME + page;
    }
    let pages = size?;
    // A page written more than once is as its last writing left it.
    let mut over = HashMap::new();
    for &(number, from) in &found[..finished] {
        if number != 0 && number <= pages {
            over.insert(number, journal[from..from + page].to_vec());
        }
    }
    Some((page, pages, over))
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-journal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// What a database opened from `bytes` alone says its rows are.
    fn rows(bytes: Vec<u8>) -> Vec<(i64, String)> {
        let mut database = Connection::open_in_memory().unwrap();
        database.deserialize_read_exact(rusqlite::MAIN_DB, &bytes[..], bytes.len(), true).unwrap();
        let mut query = database.prepare("SELECT id, name FROM things ORDER BY id").unwrap();
        query.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    /// A database written to as Photos writes to its own: in WAL mode, by something that
    /// still has it open, so that the latest of it is in the journal. Folded together, the
    /// two read as SQLite reads them side by side: through rows added, changed and removed,
    /// a database that grew, a journal started over with an old one's frames still behind
    /// it, and a transaction that never finished.
    #[test]
    fn a_folded_journal_reads_as_sqlite_reads_the_two() {
        let dir = temp("fold");
        let path = dir.join("things.sqlite");
        let journal = dir.join("things.sqlite-wal");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE things (id INTEGER PRIMARY KEY, name TEXT);").unwrap();
        let both = |path: &std::path::Path| {
            let mut database = std::fs::read(path).unwrap();
            let pages = fold(&mut database, &std::fs::read(&journal).unwrap_or_default());
            (pages, rows(database))
        };
        let told = || {
            let reader = Connection::open(&path).unwrap();
            let mut query = reader.prepare("SELECT id, name FROM things ORDER BY id").unwrap();
            query.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(Result::unwrap).collect::<Vec<(i64, String)>>()
        };

        // Everything so far is in the journal alone.
        for id in 0..400 {
            writer.execute("INSERT INTO things VALUES (?1, ?2)", (id, format!("thing {id} {}", "x".repeat(200)))).unwrap();
        }
        writer.execute("UPDATE things SET name = 'changed' WHERE id = 7", []).unwrap();
        writer.execute("DELETE FROM things WHERE id = 8", []).unwrap();
        let (pages, read) = both(&path);
        assert!(pages > 20, "the rows came out of the journal ({pages} pages)");
        // Read a piece at a time, as SQLite reads it where the database is not held whole,
        // it is the same database to the byte: whole pages, the head's odd pieces, a read
        // across pages, and one that runs off the end.
        {
            let database = std::fs::read(&path).unwrap();
            let journal = std::fs::read(&journal).unwrap();
            let mut whole = database.clone();
            fold(&mut whole, &journal);
            let folded = Folded::new(&database[..100], database.len(), &journal);
            assert_eq!(folded.size(), whole.len());
            let mut base = |from: usize, into: &mut [u8]| {
                into.copy_from_slice(&database[from..from + into.len()]);
                true
            };
            for (offset, length) in [(0, 100), (24, 16), (16, 8), (0, 4096), (4096, 4096), (4000, 5000), (whole.len() - 4096, 4096), (12345, 30000)] {
                let mut piece = vec![7; length];
                assert!(folded.read(offset, &mut piece, &mut base), "{length} bytes at {offset}");
                assert_eq!(piece, whole[offset..offset + length], "{length} bytes at {offset}");
            }
            let mut past = vec![7; 200];
            assert!(!folded.read(whole.len() - 100, &mut past, &mut base), "a read past the end is a short one");
            assert_eq!((&past[..100], &past[100..]), (&whole[whole.len() - 100..], &[0u8; 100][..]));
        }
        assert_eq!(read.len(), 399);
        assert_eq!(read, told());
        assert_eq!(read[7], (7, "changed".to_string()));

        // Brought into the database, and the journal begun again: its old frames lie behind
        // the new ones, and are not the database's any more.
        writer.execute_batch("PRAGMA wal_checkpoint(RESTART);").unwrap();
        writer.execute("UPDATE things SET name = 'later' WHERE id = 3", []).unwrap();
        writer.execute("INSERT INTO things VALUES (1000, 'new')", []).unwrap();
        let (pages, read) = both(&path);
        assert!((1..20).contains(&pages), "only the new frames count ({pages} pages)");
        assert_eq!(read, told());
        assert_eq!((read[3].1.as_str(), read.last().unwrap().1.as_str()), ("later", "new"));

        // A transaction still open has written frames that finish nothing.
        writer.execute_batch("BEGIN; UPDATE things SET name = 'unfinished';").unwrap();
        writer.execute_batch("PRAGMA cache_spill = 1;").ok();
        let (_, read) = both(&path);
        assert_eq!(read, told());
        assert!(read.iter().all(|(_, name)| name != "unfinished"));
        writer.execute_batch("ROLLBACK;").unwrap();

        // With no journal, or with what is no journal, the database is read as it is.
        let mut alone = std::fs::read(&path).unwrap();
        assert_eq!(fold(&mut alone, b"not a journal"), 0);
        assert_eq!((alone[18], alone[19]), (1, 1));
        assert!(!rows(alone).is_empty());
        drop(writer);
        std::fs::remove_dir_all(dir).ok();
    }
}
