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

fn read_ifd0(file: &mut (impl Read + Seek)) -> Result<Ifd0, String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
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
    read_ifd_at(file, order, offset)
}

fn read_ifd_at(file: &mut (impl Read + Seek), order: Order, offset: u32) -> Result<Ifd0, String> {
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
    read_tag(path, XML_PACKET)
}

pub(crate) fn read_tag(path: &Path, tag: u16) -> Result<Option<Vec<u8>>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    read_tag_from(&mut file, tag)
}

fn read_tag_from(file: &mut (impl Read + Seek), tag: u16) -> Result<Option<Vec<u8>>, String> {
    let ifd = read_ifd0(file)?;
    let order = ifd.order;
    let Some(entry) = ifd.entries.iter().find(|e| order.u16(&e[..2]) == tag) else {
        return Ok(None);
    };
    let size = match order.u16(&entry[2..]) {
        1 | 2 | 7 => 1,
        3 => 2,
        4 => 4,
        5 | 10 => 8,
        _ => return Err("Invalid TIFF metadata field type".into()),
    };
    let count = (order.u32(&entry[4..]) as usize)
        .checked_mul(size)
        .filter(|n| *n <= 32 * 1024 * 1024)
        .ok_or("TIFF metadata field is too large")?;
    if count <= 4 {
        return Ok(Some(entry[8..8 + count].to_vec()));
    }
    let offset = order.u32(&entry[8..]);
    if u64::from(offset) + count as u64 > file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())? {
        return Err("Truncated TIFF metadata".into());
    }
    file.seek(SeekFrom::Start(offset as u64)).map_err(|e| e.to_string())?;
    let mut packet = vec![0u8; count];
    file.read_exact(&mut packet).map_err(|_| "damaged XMP packet")?;
    Ok(Some(packet))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MERGE_MODEL: &str = "Laika Linear Merge";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const CAMERA_MODEL: u16 = 50708;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn is_merged_dng(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
        && read_tag(path, CAMERA_MODEL).ok().flatten()
            .is_some_and(|value| value.strip_suffix(&[0]) == Some(MERGE_MODEL.as_bytes()))
}

/// A linear DNG with uncompressed RGB in a single strip. The baseline exposure preserves
/// highlight headroom while keeping the samples within the full 16-bit sensor range.
// This product includes DNG technology under license by Adobe.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn write_merged_dng(
    writer: impl Write + Seek,
    width: u32,
    height: u32,
    linear: &[f32],
) -> Result<(), String> {
    use tiff::encoder::{SRational, TiffEncoder, TiffValue, colortype::RGB8};
    use tiff::tags::{Tag, Type};
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > (u64::from(u32::MAX) - 1024 * 1024) / 6
        || pixels * 3 != linear.len() as u64
    {
        return Err("Invalid merged DNG dimensions.".into());
    }
    struct Matrix([i32; 9]);
    impl TiffValue for Matrix {
        const BYTE_LEN: u8 = 8;
        const FIELD_TYPE: Type = Type::SRATIONAL;
        fn count(&self) -> usize { self.0.len() }
        fn data(&self) -> std::borrow::Cow<'_, [u8]> {
            let bytes = self.0.iter().flat_map(|n| n.to_ne_bytes().into_iter().chain(1_000_000i32.to_ne_bytes())).collect();
            std::borrow::Cow::Owned(bytes)
        }
    }
    let levels = linear.iter().copied().fold(1.0_f32, f32::max).log2().ceil();
    if !levels.is_finite() || levels > 64.0 {
        return Err("The merge produced invalid exposure values.".into());
    }
    let multiplier = 65535.0 / levels.exp2();
    let mut samples = Vec::new();
    samples.try_reserve_exact(linear.len()).map_err(|_| "Not enough memory to encode the DNG.")?;
    samples.extend(linear.iter().map(|value| (value * multiplier).round() as u16));
    let write = || -> tiff::TiffResult<()> {
        let mut tiff = TiffEncoder::new(writer)?;
        let mut raw = tiff.extra_directory()?;
        let offset = raw.write_data(samples.as_slice())?;
        raw.write_tag(Tag::NewSubfileType, 0u32)?;
        raw.write_tag(Tag::ImageWidth, width)?;
        raw.write_tag(Tag::ImageLength, height)?;
        raw.write_tag(Tag::BitsPerSample, &[16u16; 3][..])?;
        raw.write_tag(Tag::Compression, 1u16)?;
        raw.write_tag(Tag::PhotometricInterpretation, 34892u16)?; // LinearRaw
        raw.write_tag(Tag::SamplesPerPixel, 3u16)?;
        raw.write_tag(Tag::StripOffsets, offset as u32)?;
        raw.write_tag(Tag::RowsPerStrip, height)?;
        raw.write_tag(Tag::StripByteCounts, (samples.len() * 2) as u32)?;
        raw.write_tag(Tag::PlanarConfiguration, 1u16)?;
        raw.write_tag(Tag::Unknown(50714), &[0u16; 3][..])?; // BlackLevel
        raw.write_tag(Tag::Unknown(50717), &[65535u32; 3][..])?; // WhiteLevel
        raw.write_tag(Tag::Unknown(50719), &[0u32, 0][..])?; // DefaultCropOrigin
        raw.write_tag(Tag::Unknown(50720), &[width, height][..])?; // DefaultCropSize
        raw.write_tag(Tag::Unknown(50829), &[0u32, 0, height, width][..])?; // ActiveArea
        let raw = raw.finish_with_offsets()?.offset;

        let factor = (width.max(height) as f32 / 256.0).max(1.0);
        let (w, h) = ((width as f32 / factor).round().max(1.0) as u32, (height as f32 / factor).round().max(1.0) as u32);
        let mut preview = Vec::with_capacity(w as usize * h as usize * 3);
        for y in 0..h {
            for x in 0..w {
                let sx = ((f64::from(x) + 0.5) / f64::from(w) * f64::from(width)) as usize;
                let sy = ((f64::from(y) + 0.5) / f64::from(h) * f64::from(height)) as usize;
                let at = (sy * width as usize + sx) * 3;
                preview.extend(linear[at..at + 3].iter().map(|&v| {
                    (super::develop::encode_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8
                }));
            }
        }
        let mut thumbnail = tiff.new_image::<RGB8>(w, h)?;
        let tags = thumbnail.encoder();
        tags.write_tag(Tag::SubIfd, raw)?;
        tags.write_tag(Tag::NewSubfileType, 1u32)?;
        tags.write_tag(Tag::Orientation, 1u16)?;
        tags.write_tag(Tag::Software, "Laika")?;
        tags.write_tag(Tag::Make, "Laika")?;
        tags.write_tag(Tag::Model, MERGE_MODEL)?;
        tags.write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])?; // DNGVersion
        tags.write_tag(Tag::Unknown(50707), &[1u8, 1, 0, 0][..])?; // LinearRaw with three planes
        tags.write_tag(Tag::Unknown(CAMERA_MODEL), MERGE_MODEL)?;
        tags.write_tag(Tag::Unknown(50728), &[1u16; 3][..])?; // AsShotNeutral
        tags.write_tag(Tag::Unknown(50730), SRational { n: levels as i32, d: 1 })?;
        tags.write_tag(Tag::Unknown(50778), 21u16)?; // D65
        // ColorMatrix1 converts XYZ under D65 to the stored linear sRGB coordinates.
        let matrix = [3240454, -1537139, -498531, -969266, 1876011, 41556, 55643, -204026, 1057225];
        tags.write_tag(Tag::Unknown(50721), Matrix(matrix))?;
        thumbnail.write_data(&preview)
    };
    write().map_err(|error| error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn read_merged_dng(path: &Path, edge: Option<u32>) -> Option<Result<super::SourceImage, String>> {
    if !is_merged_dng(path) {
        return None;
    }
    Some((|| {
        let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let ifd = read_ifd0(&mut file)?;
        let order = ifd.order;
        let offset = scalar(&ifd, 330).ok_or("Missing merge SubIFD.")?;
        let raw = read_ifd_at(&mut file, order, offset)?;
        let scalar = |tag| scalar(&raw, tag);
        let (width, height) = scalar(256).zip(scalar(257)).ok_or("Missing merge dimensions.")?;
        let count = u64::from(width).checked_mul(u64::from(height)).and_then(|n| n.checked_mul(6))
            .filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
            .ok_or("Invalid merge dimensions.")?;
        let offset = u64::from(scalar(273).ok_or("Missing merge strip.")?);
        if scalar(279).map(u64::from) != Some(count)
            || scalar(259) != Some(1)
            || scalar(262) != Some(34892)
            || scalar(277) != Some(3)
            || scalar(278) != Some(height)
            || scalar(284) != Some(1)
            || offset + count > file.metadata().map_err(|e| e.to_string())?.len()
        {
            return Err("Unsupported or damaged Laika merge data.".into());
        }
        let exposure = read_tag_from(&mut file, 50730)?.ok_or("Missing merge exposure.")?;
        if exposure.len() != 8 || order.u32(&exposure[4..]) != 1 || order.u32(&exposure[..4]) > 64 {
            return Err("Invalid merge exposure.".into());
        }
        let gain = (order.u32(&exposure[..4]) as f32).exp2() / 65535.0;
        file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        let (ow, oh) = if let Some(edge) = edge.filter(|edge| *edge < width.max(height)) {
            let scale = edge.max(1) as f64 / f64::from(width.max(height));
            ((f64::from(width) * scale).round().max(1.0) as u32, (f64::from(height) * scale).round().max(1.0) as u32)
        } else {
            (width, height)
        };
        let row_size = width as usize * 6;
        let mut row = Vec::new();
        row.try_reserve_exact(row_size).map_err(|_| "Not enough memory for a merge row.")?;
        row.resize(row_size, 0);
        let mut pixels = Vec::new();
        let samples = ow as usize * oh as usize * 3;
        pixels.try_reserve_exact(samples).map_err(|_| "Not enough memory for this merge.")?;
        pixels.resize(samples, 0.0);
        let mut file = std::io::BufReader::new(file);
        for y in 0..u64::from(height) {
            file.read_exact(&mut row).map_err(|e| e.to_string())?;
            let oy = (y * u64::from(oh) / u64::from(height)) as usize;
            for (x, pixel) in row.chunks_exact(6).enumerate() {
                let ox = (x as u64 * u64::from(ow) / u64::from(width)) as usize;
                let at = (oy * ow as usize + ox) * 3;
                for (dst, bytes) in pixels[at..at + 3].iter_mut().zip(pixel.chunks_exact(2)) {
                    *dst += f32::from(order.u16(bytes));
                }
            }
        }
        for y in 0..u64::from(oh) {
            let rows = (((y + 1) * u64::from(height)).div_ceil(u64::from(oh))) - (y * u64::from(height)).div_ceil(u64::from(oh));
            for x in 0..u64::from(ow) {
                let cols = (((x + 1) * u64::from(width)).div_ceil(u64::from(ow))) - (x * u64::from(width)).div_ceil(u64::from(ow));
                let at = (y as usize * ow as usize + x as usize) * 3;
                for v in &mut pixels[at..at + 3] {
                    *v *= gain / (rows * cols) as f32;
                }
            }
        }
        Ok(super::SourceImage::from_wide(ow, oh, pixels).at_scale(ow as f32 / width as f32))
    })())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn scalar(ifd: &Ifd0, tag: u16) -> Option<u32> {
    let order = ifd.order;
    let field = ifd.entries.iter().find(|entry| order.u16(&entry[..2]) == tag)?;
    if order.u32(&field[4..8]) != 1 {
        return None;
    }
    match order.u16(&field[2..4]) {
        3 => Some(u32::from(order.u16(&field[8..10]))),
        4 | 13 => Some(order.u32(&field[8..12])),
        _ => None,
    }
}

pub(crate) fn icc_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    read_tag_from(&mut std::io::Cursor::new(bytes), 34675).ok().flatten()
}

/// Return the XML document without the optional XMP processing instructions.
pub(super) fn packet_body(mut bytes: &[u8]) -> &[u8] {
    const XPACKET_START: &[u8] = b"<?xpacket begin=";
    const XPACKET_END: &[u8] = b"<?xpacket end=";
    bytes = bytes.trim_ascii();
    bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).trim_ascii_start();
    while bytes.starts_with(XPACKET_START) && bytes.ends_with(b"?>") {
        let Some(start) = bytes.windows(2).position(|pair| pair == b"?>") else { break };
        let Some(end) = bytes.windows(XPACKET_END.len()).rposition(|window| window == XPACKET_END) else { break };
        let Some(body) = bytes.get(start + 2..end) else { break };
        bytes = body.trim_ascii();
    }
    bytes
}

/// Wrap serialized XMP in a packet with `padding` bytes of whitespace for in-place updates.
fn wrap(xmp: &[u8], padding: usize) -> Vec<u8> {
    let mut out = b"<?xpacket begin=\"\xEF\xBB\xBF\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n".to_vec();
    out.extend_from_slice(packet_body(xmp));
    out.push(b'\n');
    for i in 0..padding {
        out.push(if i % 100 == 99 { b'\n' } else { b' ' });
    }
    out.extend_from_slice(b"<?xpacket end=\"w\"?>");
    out
}

/// Replace the XMP packet of the TIFF-based file at `path` with serialized XMP.
/// The change is made on a copy that's synced and renamed over the original.
pub fn write(path: &Path, xmp: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        return super::metadata_file::replace_file(path, |file| {
            std::io::copy(&mut std::fs::File::open(path).map_err(|e| e.to_string())?, file).map_err(|e| e.to_string())?;
            patch(file, xmp)
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let name = path.file_name().ok_or("bad path")?.to_string_lossy();
        let temp = path.with_file_name(format!(".{name}.laika-partial"));
        // On APFS this is a clone, so even a large DNG costs nothing to copy.
        std::fs::copy(path, &temp).map_err(|e| e.to_string())?;
        let result = (|| {
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&temp)
                .map_err(|e| e.to_string())?;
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
}

fn patch(file: &mut (impl Read + Write + Seek), xmp: &[u8]) -> Result<(), String> {
    let ifd = read_ifd0(file)?;
    let order = ifd.order;
    let io = |e: std::io::Error| e.to_string();
    if let Some((offset, count)) = ifd.packet() {
        let minimal = wrap(xmp, 0);
        if count > 4
            && minimal.len() <= count as usize
            && u64::from(offset) + u64::from(count) <= file.seek(SeekFrom::End(0)).map_err(io)?
        {
            // Fits: overwrite in place, padded out to the old length.
            let packet = wrap(xmp, count as usize - minimal.len());
            file.seek(SeekFrom::Start(offset as u64)).map_err(io)?;
            return file.write_all(&packet).map_err(io);
        }
    }
    let packet = wrap(xmp, PADDING);
    let entry = append_tag(file, order, XML_PACKET, &packet)?;
    replace_entries(file, ifd, [entry])
}

fn aligned_end(file: &mut (impl Write + Seek)) -> Result<u32, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut end = file.seek(SeekFrom::End(0)).map_err(io)?;
    if end % 2 == 1 {
        file.write_all(&[0]).map_err(io)?;
        end += 1;
    }
    u32::try_from(end).map_err(|_| "file too large for TIFF".into())
}

fn append_tag(file: &mut (impl Write + Seek), order: Order, tag: u16, value: &[u8]) -> Result<[u8; 12], String> {
    let mut entry = [0u8; 12];
    entry[0..2].copy_from_slice(&order.put_u16(tag));
    entry[2..4].copy_from_slice(&order.put_u16(TYPE_BYTE));
    let len = u32::try_from(value.len()).map_err(|_| "TIFF metadata is too large")?;
    entry[4..8].copy_from_slice(&order.put_u32(len));
    if value.len() <= 4 {
        entry[8..8 + value.len()].copy_from_slice(value);
    } else {
        let offset = aligned_end(file)?;
        entry[8..12].copy_from_slice(&order.put_u32(offset));
        file.write_all(value).map_err(|e| e.to_string())?;
    }
    Ok(entry)
}

fn replace_entries(file: &mut (impl Write + Seek), ifd: Ifd0, replacement: impl IntoIterator<Item = [u8; 12]>) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let order = ifd.order;
    let mut entries = ifd.entries;
    for entry in replacement {
        entries.retain(|e| e[..2] != entry[..2]);
        entries.push(entry);
    }
    entries.sort_by_key(|e| order.u16(&e[0..2]));
    let ifd_offset = aligned_end(file)?;
    let count = u16::try_from(entries.len()).map_err(|_| "Too many TIFF fields")?;
    let mut block = order.put_u16(count).to_vec();
    for e in &entries {
        block.extend_from_slice(e);
    }
    block.extend_from_slice(&ifd.next);
    file.write_all(&block).map_err(io)?;
    // Point the header at the new IFD0. The old one is left in place, unreferenced.
    file.seek(SeekFrom::Start(4)).map_err(io)?;
    file.write_all(&order.put_u32(ifd_offset)).map_err(io)
}

#[cfg(target_os = "linux")]
pub(crate) fn finish_export(bytes: &mut Vec<u8>, xmp: &[u8], iim: &[u8], exif: &[u8]) -> Result<(), String> {
    let mut file = std::io::Cursor::new(bytes);
    let mut ifd = read_ifd0(&mut file)?;
    let order = ifd.order;
    // ICC.1 designates TIFF's profile field as UNDEFINED (7). The image encoder
    // initially stores the profile using BYTE. Its payload and offset stay intact.
    if let Some(profile) = ifd.entries.iter_mut().find(|entry| order.u16(&entry[..2]) == 34675) {
        profile[2..4].copy_from_slice(&order.put_u16(7));
    }
    let mut entries = Vec::new();
    if !xmp.is_empty() {
        entries.push(append_tag(&mut file, order, XML_PACKET, &wrap(xmp, PADDING))?);
    }
    if !iim.is_empty() {
        entries.push(append_tag(&mut file, order, 33723, iim)?);
    }
    if !exif.is_empty() {
        // The EXIF writer produced a separate TIFF. Move its data and child directories
        // as a block, rebasing the offsets before merging its IFD0 into the image's IFD0.
        if exif.get(..2) != Some(if order.0 { b"II" } else { b"MM" }) {
            return Err("The export's EXIF has a different byte order from the TIFF".into());
        }
        let base = aligned_end(&mut file)?;
        let mut block = exif.to_vec();
        let first = order.u32(block.get(4..8).ok_or("Truncated EXIF header")?) as usize;
        let range = rebase_exif(&mut block, first, base, order, 0)?;
        entries.extend(block[range].chunks_exact(12).map(|entry| <[u8; 12]>::try_from(entry).unwrap()));
        file.write_all(&block).map_err(|e| e.to_string())?;
    }
    replace_entries(&mut file, ifd, entries)
}

#[cfg(target_os = "linux")]
fn rebase_exif(block: &mut [u8], ifd: usize, base: u32, order: Order, depth: usize) -> Result<std::ops::Range<usize>, String> {
    if depth > 3 {
        return Err("Invalid nested EXIF directory".into());
    }
    let count = order.u16(block.get(ifd..ifd + 2).ok_or("Truncated EXIF directory")?) as usize;
    let range = ifd + 2..ifd + 2 + 12 * count;
    if range.end + 4 > block.len() {
        return Err("Truncated EXIF directory".into());
    }
    for start in range.clone().step_by(12) {
        let entry = &block[start..start + 12];
        let width = match order.u16(&entry[2..]) {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return Err("Unsupported EXIF field type".into()),
        };
        let child = matches!(order.u16(entry), 0x8769 | 0x8825 | 0xa005);
        if child || u64::from(order.u32(&entry[4..])) * width > 4 {
            let old = order.u32(&entry[8..]);
            if child {
                rebase_exif(block, old as usize, base, order, depth + 1)?;
            }
            let offset = old.checked_add(base).ok_or("File too large for TIFF EXIF")?;
            block[start + 8..start + 12].copy_from_slice(&order.put_u32(offset));
        }
    }
    Ok(range)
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
            let replacement = b"<x:xmpmeta>second, a little longer</x:xmpmeta>";
            write(&path, &wrap(replacement, 64)).unwrap();
            let second = String::from_utf8(read(&path).unwrap().unwrap()).unwrap();
            assert!(second.contains("second") && !second.contains("first"));
            assert_eq!(second.matches("<?xpacket begin=").count(), 1);
            assert_eq!(packet_body(second.as_bytes()), replacement);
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
