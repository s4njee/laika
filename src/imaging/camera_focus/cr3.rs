//! Canon CR3 has separate TIFF blocks for IFD0 and maker notes inside its movie metadata.

use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
};

use super::{Point, Tiff, canon, orient};

const CANON_METADATA: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

pub(super) fn read(path: &Path) -> Option<Vec<Point>> {
    let file = File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let mut file = BufReader::new(file);
    let (_, movie) = boxes(&mut file, 0..end, b"moov", |_| true)?;
    let (_, metadata) = boxes(&mut file, movie, b"uuid", |header| header == CANON_METADATA)?;
    let (_, maker) = boxes(&mut file, metadata.clone(), b"CMT3", |_| true)?;
    let maker = block(&mut file, maker)?;
    let (tiff, ifd) = Tiff::embedded(&maker)?;
    let mut points = canon(&tiff, ifd);
    if !points.is_empty() {
        let orientation = boxes(&mut file, metadata, b"CMT1", |_| true)
            .and_then(|(_, range)| block(&mut file, range))
            .and_then(|bytes| exif::Reader::new().read_raw(bytes).ok())
            .and_then(|exif| {
                exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                    .and_then(|field| field.value.get_uint(0))
            })
            .map(u64::from);
        orient(&mut points, orientation);
    }
    Some(points)
}

fn block(file: &mut BufReader<File>, range: Range<u64>) -> Option<Vec<u8>> {
    // Only metadata boxes are read. Bound their size independently of the raw image payload.
    let len = usize::try_from(range.end - range.start).ok()?;
    if len > 16 * 1024 * 1024 {
        return None;
    }
    file.seek(SeekFrom::Start(range.start)).ok()?;
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Find a direct child box, skipping image data with seeks.
fn boxes(
    file: &mut BufReader<File>,
    parent: Range<u64>,
    kind: &[u8; 4],
    accepts_uuid: impl Fn([u8; 16]) -> bool,
) -> Option<(u64, Range<u64>)> {
    let mut at = parent.start;
    while parent.end.checked_sub(at)? >= 8 {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut header = [0; 8];
        file.read_exact(&mut header).ok()?;
        let mut data_at = at + 8;
        let length = match u32::from_be_bytes(header[..4].try_into().ok()?) {
            0 => parent.end - at,
            1 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended).ok()?;
                data_at += 8;
                u64::from_be_bytes(extended)
            }
            size => u64::from(size),
        };
        let end = at.checked_add(length)?;
        if end < data_at || end > parent.end {
            return None;
        }
        if &header[4..] == kind {
            if kind != b"uuid" {
                return Some((at, data_at..end));
            }
            if end - data_at < 16 {
                return None;
            }
            let mut uuid = [0; 16];
            file.read_exact(&mut uuid).ok()?;
            if accepts_uuid(uuid) {
                return Some((at, data_at + 16..end));
            }
        }
        at = end;
    }
    None
}
