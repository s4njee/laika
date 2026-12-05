//! The XMP packet of a TIFF-based file (DNG, TIFF), read and replaced without touching anything
//! else.
//!
//! XMP lives in IFD0 tag 700 (XMLPacket). A new packet that fits in the old one's space is
//! written over it, padded as the XMP spec intends. Otherwise the packet and a copy of IFD0 that
//! points at it are appended, and the header is pointed at the new IFD0. Every other offset in
//! the file stays valid, since no existing byte moves. ImageIO can read DNG but can't write it,
//! which is why this exists.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const XML_PACKET: u16 = 700;
const TYPE_BYTE: u16 = 1;
/// Room left in an appended packet for later edits, as Adobe's writers do.
const PADDING: usize = 2048;

#[derive(Clone, Copy)]
struct Order(bool); // true = little-endian ("II")

impl Order {
    fn u16(self, b: &[u8]) -> u16 {
        let a = [b[0], b[1]];
        if self.0 { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) }
    }
    fn u32(self, b: &[u8]) -> u32 {
        let a = [b[0], b[1], b[2], b[3]];
        if self.0 { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) }
    }
    fn put_u16(self, v: u16) -> [u8; 2] {
        if self.0 { v.to_le_bytes() } else { v.to_be_bytes() }
    }
    fn put_u32(self, v: u32) -> [u8; 4] {
        if self.0 { v.to_le_bytes() } else { v.to_be_bytes() }
    }
}

struct Ifd0 {
    order: Order,
    /// Raw 12-byte entries, in file order.
    entries: Vec<[u8; 12]>,
    next: [u8; 4],
}

impl Ifd0 {
    fn packet(&self) -> Option<(u32, u32)> {
        self.entries.iter().find(|e| self.order.u16(&e[0..2]) == XML_PACKET).map(|e| {
            let count = self.order.u32(&e[4..8]);
            (self.order.u32(&e[8..12]), count)
        })
    }
}

fn read_ifd0(file: &mut std::fs::File) -> Result<Ifd0, String> {
    let mut header = [0u8; 8];
    file.read_exact(&mut header).map_err(|_| "not a TIFF file")?;
    let order = match &header[0..2] {
        b"II" => Order(true),
        b"MM" => Order(false),
        _ => return Err("not a TIFF file".into()),
    };
    if order.u16(&header[2..4]) != 42 {
        return Err("not a classic TIFF file".into());
    }
    let offset = order.u32(&header[4..8]);
    file.seek(SeekFrom::Start(offset as u64)).map_err(|e| e.to_string())?;
    let mut count = [0u8; 2];
    file.read_exact(&mut count).map_err(|_| "damaged TIFF directory")?;
    let n = order.u16(&count) as usize;
    let mut raw = vec![0u8; n * 12 + 4];
    file.read_exact(&mut raw).map_err(|_| "damaged TIFF directory")?;
    let entries = raw[..n * 12].chunks_exact(12).map(|c| c.try_into().unwrap()).collect();
    let next = raw[n * 12..].try_into().unwrap();
    Ok(Ifd0 { order, entries, next })
}

/// The file's XMP packet, if it has one.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let ifd = read_ifd0(&mut file)?;
    let Some((offset, count)) = ifd.packet() else { return Ok(None) };
    file.seek(SeekFrom::Start(offset as u64)).map_err(|e| e.to_string())?;
    let mut packet = vec![0u8; count as usize];
    file.read_exact(&mut packet).map_err(|_| "damaged XMP packet")?;
    Ok(Some(packet))
}

/// Wrap serialized XMP in a packet with `padding` bytes of whitespace for in-place updates.
fn wrap(xmp: &[u8], padding: usize) -> Vec<u8> {
    let mut out = b"<?xpacket begin=\"\xEF\xBB\xBF\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n".to_vec();
    out.extend_from_slice(xmp.trim_ascii_end());
    out.push(b'\n');
    for i in 0..padding {
        out.push(if i % 100 == 99 { b'\n' } else { b' ' });
    }
    out.extend_from_slice(b"<?xpacket end=\"w\"?>");
    out
}

/// Replace the XMP packet of the TIFF-based file at `path` with `xmp` (serialized XMP, no packet
/// wrapper). The change is made on a copy that's synced and renamed over the original.
pub fn write(path: &Path, xmp: &[u8]) -> Result<(), String> {
    let name = path.file_name().ok_or("bad path")?.to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.laika-partial"));
    // On APFS this is a clone, so even a large DNG costs nothing to copy.
    std::fs::copy(path, &temp).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(&temp).map_err(|e| e.to_string())?;
        patch(&mut file, xmp)?;
        file.sync_all().map_err(|e| e.to_string())
    })();
    match result.and_then(|()| std::fs::rename(&temp, path).map_err(|e| e.to_string())) {
        Ok(()) => Ok(()),
        Err(e) => {
            std::fs::remove_file(&temp).ok();
            Err(e)
        }
    }
}

fn patch(file: &mut std::fs::File, xmp: &[u8]) -> Result<(), String> {
    let ifd = read_ifd0(file)?;
    let order = ifd.order;
    let io = |e: std::io::Error| e.to_string();
    if let Some((offset, count)) = ifd.packet() {
        let minimal = wrap(xmp, 0);
        if minimal.len() <= count as usize {
            // Fits: overwrite in place, padded out to the old length.
            let packet = wrap(xmp, count as usize - minimal.len());
            file.seek(SeekFrom::Start(offset as u64)).map_err(io)?;
            return file.write_all(&packet).map_err(io);
        }
    }
    let packet = wrap(xmp, PADDING);
    let mut end = file.seek(SeekFrom::End(0)).map_err(io)?;
    if end % 2 == 1 {
        file.write_all(&[0]).map_err(io)?;
        end += 1;
    }
    let packet_offset = u32::try_from(end).map_err(|_| "file too large for TIFF")?;
    file.write_all(&packet).map_err(io)?;
    let mut entry = [0u8; 12];
    entry[0..2].copy_from_slice(&order.put_u16(XML_PACKET));
    entry[2..4].copy_from_slice(&order.put_u16(TYPE_BYTE));
    entry[4..8].copy_from_slice(&order.put_u32(packet.len() as u32));
    entry[8..12].copy_from_slice(&order.put_u32(packet_offset));
    let mut entries: Vec<[u8; 12]> =
        ifd.entries.iter().filter(|e| order.u16(&e[0..2]) != XML_PACKET).copied().collect();
    entries.push(entry);
    entries.sort_by_key(|e| order.u16(&e[0..2]));
    let mut ifd_offset = packet_offset as u64 + packet.len() as u64;
    if ifd_offset % 2 == 1 {
        file.write_all(&[0]).map_err(io)?;
        ifd_offset += 1;
    }
    let ifd_offset = u32::try_from(ifd_offset).map_err(|_| "file too large for TIFF")?;
    let mut block = order.put_u16(entries.len() as u16).to_vec();
    for e in &entries {
        block.extend_from_slice(e);
    }
    block.extend_from_slice(&ifd.next);
    file.write_all(&block).map_err(io)?;
    // Point the header at the new IFD0. The old one is left in place, unreferenced.
    file.seek(SeekFrom::Start(4)).map_err(io)?;
    file.write_all(&order.put_u32(ifd_offset)).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal little- or big-endian TIFF: one IFD with a width tag and a strip offset pointing
    /// at data after the IFD.
    fn tiny_tiff(little: bool) -> Vec<u8> {
        let o = Order(little);
        let mut f = if little { b"II".to_vec() } else { b"MM".to_vec() };
        f.extend_from_slice(&o.put_u16(42));
        f.extend_from_slice(&o.put_u32(8));
        f.extend_from_slice(&o.put_u16(2));
        for (tag, value) in [(256u16, 7u32), (273, 38)] {
            f.extend_from_slice(&o.put_u16(tag));
            f.extend_from_slice(&o.put_u16(4));
            f.extend_from_slice(&o.put_u32(1));
            f.extend_from_slice(&o.put_u32(value));
        }
        f.extend_from_slice(&o.put_u32(0));
        f.extend_from_slice(b"PIXELDATA");
        f
    }

    #[test]
    fn adds_then_replaces_a_packet() {
        let dir = std::env::temp_dir().join(format!("laika-tiff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for little in [true, false] {
            let path = dir.join(format!("t{little}.tif"));
            std::fs::write(&path, tiny_tiff(little)).unwrap();
            assert_eq!(read(&path).unwrap(), None);
            write(&path, b"<x:xmpmeta>first</x:xmpmeta>").unwrap();
            let first = String::from_utf8(read(&path).unwrap().unwrap()).unwrap();
            assert!(first.contains("first") && first.ends_with("<?xpacket end=\"w\"?>"));
            let size = std::fs::metadata(&path).unwrap().len();
            // A packet that fits is rewritten in place: same size, same length.
            write(&path, b"<x:xmpmeta>second, a little longer</x:xmpmeta>").unwrap();
            let second = String::from_utf8(read(&path).unwrap().unwrap()).unwrap();
            assert!(second.contains("second") && !second.contains("first"));
            assert_eq!((second.len(), std::fs::metadata(&path).unwrap().len()), (first.len(), size));
            // One that doesn't is appended with a new IFD0.
            let big = format!("<x:xmpmeta>{}</x:xmpmeta>", "x".repeat(5000));
            write(&path, big.as_bytes()).unwrap();
            assert!(String::from_utf8(read(&path).unwrap().unwrap()).unwrap().contains(&big));
            // The other tags still read, and the data they point at is where it was.
            let bytes = std::fs::read(&path).unwrap();
            let mut file = std::fs::File::open(&path).unwrap();
            let ifd = read_ifd0(&mut file).unwrap();
            let o = ifd.order;
            let tags: Vec<u16> = ifd.entries.iter().map(|e| o.u16(&e[0..2])).collect();
            assert_eq!(tags, [256, 273, 700]);
            let strip = o.u32(&ifd.entries[1][8..12]) as usize;
            assert_eq!(&bytes[strip..strip + 9], b"PIXELDATA");
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
