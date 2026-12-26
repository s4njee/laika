//! File containers for portable metadata. JPEG scan data and PNG image chunks are copied verbatim.

use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::tiff_xmp;

pub(crate) const MAX_PACKET: usize = 32 * 1024 * 1024;
const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXTENDED_XMP: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const PHOTOSHOP: &[u8] = b"Photoshop 3.0\0";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_XMP: &[u8] = b"XML:com.adobe.xmp\0";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Jpeg,
    Png,
    Tiff,
}

fn container(header: &[u8]) -> Option<Container> {
    if header.starts_with(&[0xff, 0xd8]) {
        Some(Container::Jpeg)
    } else if header.starts_with(PNG) {
        Some(Container::Png)
    } else if header.starts_with(b"II\x2a\0") || header.starts_with(b"MM\0\x2a") {
        Some(Container::Tiff)
    } else {
        None
    }
}

#[derive(Default)]
pub(crate) struct Embedded {
    pub xmp: Option<Vec<u8>>,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub iim: Option<Vec<u8>>,
}

pub(crate) fn read(path: &Path) -> Result<Embedded, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut file = BufReader::new(file);
    let mut header = [0; 8];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    match container(&header) {
        Some(Container::Tiff) => Ok(Embedded {
            xmp: tiff_xmp::read(path)?,
            iim: tiff_xmp::read_tag(path, 33723)?,
        }),
        Some(Container::Jpeg) => read_jpeg(&mut file),
        Some(Container::Png) => read_png(&mut file),
        None if header.starts_with(b"RIFF") && path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("webp")) => {
            use image::ImageDecoder;
            file.seek(SeekFrom::Start(0)).map_err(|error| error.to_string())?;
            let mut decoder = image::codecs::webp::WebPDecoder::new(file).map_err(|error| error.to_string())?;
            let xmp = decoder.xmp_metadata().map_err(|error| error.to_string())?;
            Ok(Embedded { xmp, iim: None })
        }
        None => Ok(Embedded::default()),
    }
}

fn read_jpeg(file: &mut (impl Read + Seek)) -> Result<Embedded, String> {
    let mut embedded = Embedded::default();
    file.seek(SeekFrom::Start(2)).map_err(|e| e.to_string())?;
    let mut marker = [0; 1];
    loop {
        file.read_exact(&mut marker).map_err(|_| "Truncated JPEG header")?;
        if marker[0] != 0xff {
            return Err("Invalid JPEG marker".into());
        }
        while marker[0] == 0xff {
            file.read_exact(&mut marker).map_err(|_| "Truncated JPEG marker")?;
        }
        let marker = marker[0];
        if matches!(marker, 0xda | 0xd9) {
            return Ok(embedded);
        }
        if marker == 1 {
            continue;
        }
        let mut len = [0; 2];
        file.read_exact(&mut len).map_err(|_| "Truncated JPEG segment")?;
        let len = u16::from_be_bytes(len).checked_sub(2).ok_or("Invalid JPEG segment length")?;
        if (marker == 0xe1 && embedded.xmp.is_none()) || (marker == 0xed && embedded.iim.is_none()) {
            let mut body = vec![0; usize::from(len)];
            file.read_exact(&mut body).map_err(|_| "Truncated JPEG metadata segment")?;
            if marker == 0xe1 {
                embedded.xmp = body.strip_prefix(JPEG_XMP).map(<[u8]>::to_vec);
            } else {
                embedded.iim = photoshop_iptc(&body).map(<[u8]>::to_vec);
            }
        } else {
            file.seek(SeekFrom::Current(i64::from(len))).map_err(|e| e.to_string())?;
        }
    }
}

fn read_png(file: &mut (impl Read + Seek)) -> Result<Embedded, String> {
    loop {
        let mut header = [0; 8];
        file.read_exact(&mut header).map_err(|_| "Truncated PNG chunk")?;
        let length = u32::from_be_bytes(header[..4].try_into().unwrap());
        let kind = &header[4..];
        if kind == b"IEND" {
            return Ok(Embedded::default());
        }
        if kind == b"iTXt" && length >= PNG_XMP.len() as u32 {
            let mut prefix = [0; PNG_XMP.len()];
            file.read_exact(&mut prefix).map_err(|_| "Truncated PNG metadata chunk")?;
            let remaining = length - PNG_XMP.len() as u32;
            if prefix == PNG_XMP {
                if remaining as usize > MAX_PACKET {
                    return Err("PNG XMP packet is too large".into());
                }
                let mut text = vec![0; remaining as usize];
                file.read_exact(&mut text).map_err(|_| "Truncated PNG XMP packet")?;
                return Ok(Embedded {
                    xmp: Some(png_text(&text)?),
                    iim: None,
                });
            }
            file.seek(SeekFrom::Current(i64::from(remaining) + 4)).map_err(|e| e.to_string())?;
        } else {
            file.seek(SeekFrom::Current(i64::from(length) + 4)).map_err(|e| e.to_string())?;
        }
    }
}

fn png_text(data: &[u8]) -> Result<Vec<u8>, String> {
    let [compressed, method, rest @ ..] = data else {
        return Err("Invalid PNG XMP text".into());
    };
    let mut fields = rest.splitn(3, |&byte| byte == 0);
    let text = fields.nth(2).ok_or("Invalid PNG XMP text")?;
    match (compressed, method) {
        (0, 0) if text.len() <= MAX_PACKET => Ok(text.to_vec()),
        (1, 0) => {
            let mut xml = Vec::new();
            flate2::read::ZlibDecoder::new(text)
                .take((MAX_PACKET + 1) as u64)
                .read_to_end(&mut xml)
                .map_err(|e| e.to_string())?;
            if xml.len() > MAX_PACKET {
                return Err("PNG XMP packet is too large".into());
            }
            Ok(xml)
        }
        _ => Err("Unsupported PNG XMP text".into()),
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_file(path, |file| file.write_all(bytes).map_err(|e| e.to_string()))
}

pub(crate) fn replace_file(path: &Path, write: impl FnOnce(&mut std::fs::File) -> Result<(), String>) -> Result<(), String> {
    let path = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => path.canonicalize().map_err(|e| e.to_string())?,
        Ok(_) => path.to_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_owned(),
        Err(e) => return Err(e.to_string()),
    };
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    if let Ok(meta) = path.metadata() {
        if !meta.is_file() || meta.permissions().readonly() {
            return Err("The metadata file is read-only or is not a regular file".into());
        }
        temp.as_file().set_permissions(meta.permissions()).map_err(|e| e.to_string())?;
    }
    write(temp.as_file_mut())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

pub(crate) fn write_xmp(path: &Path, xmp: &[u8]) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0; 8];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    match container(&header) {
        Some(Container::Tiff) => tiff_xmp::write(path, xmp),
        Some(kind) => {
            let mut bytes = header.to_vec();
            file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            atomic_write(path, &write_image(&bytes, kind, xmp, None)?)
        }
        None => Err("This file cannot hold embedded XMP".into()),
    }
}

/// Attach the packet and formatted IPTC data to an already-encoded export.
#[cfg(target_os = "linux")]
pub(crate) fn finish_export(mut bytes: Vec<u8>, xmp: &[u8], iim: &[u8], exif: &[u8]) -> Result<Vec<u8>, String> {
    match container(&bytes) {
        Some(Container::Tiff) => {
            tiff_xmp::finish_export(&mut bytes, xmp, iim, exif)?;
            Ok(bytes)
        }
        Some(kind) => write_image(&bytes, kind, xmp, Some(iim)),
        None => Err("Cannot attach metadata to the exported format".into()),
    }
}

fn write_image(bytes: &[u8], kind: Container, xmp: &[u8], iim: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(bytes.len() + xmp.len() + 128);
    match kind {
        Container::Jpeg => {
            out.extend_from_slice(&bytes[..2]);
            let mut wrote = false;
            let mut insert = |out: &mut Vec<u8>| -> Result<(), String> {
                if !wrote {
                    if !xmp.is_empty() {
                        jpeg_segment(out, 0xe1, &[JPEG_XMP, xmp].concat())?;
                    }
                    if let Some(data) = iim.filter(|data| !data.is_empty()) {
                        jpeg_segment(out, 0xed, &photoshop_resource(data))?;
                    }
                    wrote = true;
                }
                Ok(())
            };
            let tail = jpeg_parts(bytes, |marker, whole, data| {
                if marker == 0xe1 && data.starts_with(EXTENDED_XMP) {
                    return Err("This JPEG uses Extended XMP. Its metadata was left intact".into());
                }
                if marker != 0xe0 && marker != 0xe1 {
                    insert(&mut out)?;
                }
                if !(marker == 0xe1 && data.starts_with(JPEG_XMP)) {
                    out.extend_from_slice(whole);
                }
                Ok(())
            })?;
            insert(&mut out)?;
            out.extend_from_slice(&bytes[tail..]);
        }
        Container::Png => {
            out.extend_from_slice(PNG);
            let end = png_parts(bytes, |kind, whole, data| {
                if kind != b"iTXt" || !data.starts_with(PNG_XMP) {
                    out.extend_from_slice(whole);
                }
                if kind == b"IHDR" {
                    let text = [PNG_XMP, b"\0\0\0\0", xmp].concat();
                    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
                    out.extend_from_slice(b"iTXt");
                    out.extend_from_slice(&text);
                    let mut crc = crc32fast::Hasher::new();
                    crc.update(b"iTXt");
                    crc.update(&text);
                    out.extend_from_slice(&crc.finalize().to_be_bytes());
                }
                Ok(())
            })?;
            out.extend_from_slice(&bytes[end..]);
        }
        Container::Tiff => unreachable!("TIFF is updated by tag"),
    }
    Ok(out)
}

/// Visit metadata segments before the first scan. Return the offset of the scan or end marker.
fn jpeg_parts(bytes: &[u8], mut part: impl FnMut(u8, &[u8], &[u8]) -> Result<(), String>) -> Result<usize, String> {
    let mut at = 2;
    while bytes.get(at) == Some(&0xff) {
        let start = at;
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or("Truncated JPEG marker")?;
        at += 1;
        if matches!(marker, 0xda | 0xd9) {
            return Ok(start);
        }
        if marker == 1 {
            part(marker, &bytes[start..at], &[])?;
            continue;
        }
        let size = bytes
            .get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
            .ok_or("Truncated JPEG segment")?;
        if size < 2 || size > bytes.len() - at {
            return Err("Invalid JPEG segment length".into());
        }
        part(marker, &bytes[start..at + size], &bytes[at + 2..at + size])?;
        at += size;
    }
    Err("Missing JPEG image scan".into())
}

fn jpeg_segment(out: &mut Vec<u8>, marker: u8, value: &[u8]) -> Result<(), String> {
    let size = u16::try_from(value.len() + 2).map_err(|_| "Metadata exceeds a JPEG segment's size limit")?;
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(value);
    Ok(())
}

fn png_parts(bytes: &[u8], mut part: impl FnMut(&[u8], &[u8], &[u8]) -> Result<(), String>) -> Result<usize, String> {
    let mut at = PNG.len();
    while let Some(header) = bytes.get(at..at + 8) {
        let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let end = at
            .checked_add(12)
            .and_then(|n| n.checked_add(len))
            .filter(|n| *n <= bytes.len())
            .ok_or("Truncated PNG chunk")?;
        let kind = &header[4..];
        part(kind, &bytes[at..end], &bytes[at + 8..end - 4])?;
        if kind == b"IEND" {
            return Ok(end);
        }
        at = end;
    }
    Err("Missing PNG end chunk".into())
}

fn photoshop_iptc(bytes: &[u8]) -> Option<&[u8]> {
    let mut data = bytes.strip_prefix(PHOTOSHOP)?;
    while data.starts_with(b"8BIM") {
        let id = u16::from_be_bytes(data.get(4..6)?.try_into().ok()?);
        let name = usize::from(*data.get(6)?) + 1;
        let at = 6 + name.next_multiple_of(2);
        let count = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
        if id == 0x0404 {
            return data.get(at + 4..at + 4 + count);
        }
        data = data.get(at + 4 + count.next_multiple_of(2)..)?;
    }
    None
}

fn photoshop_resource(data: &[u8]) -> Vec<u8> {
    let mut resource = [PHOTOSHOP, b"8BIM\x04\x04\0\0"].concat();
    resource.extend_from_slice(&(data.len() as u32).to_be_bytes());
    resource.extend_from_slice(data);
    if data.len() % 2 != 0 {
        resource.push(0);
    }
    resource
}

/// The IPTC IIM records in a JPEG Photoshop resource or a TIFF tag.
#[cfg(target_os = "linux")]
pub(crate) fn iim_fields(mut bytes: &[u8]) -> Vec<(u8, u8, &[u8])> {
    let mut fields = Vec::new();
    while let [0x1c, record, dataset, high, low, rest @ ..] = bytes {
        let short = u16::from_be_bytes([*high, *low]);
        let (length, rest) = if short & 0x8000 == 0 {
            (short as usize, rest)
        } else {
            let n = usize::from(short & 0x7fff);
            if !(1..=4).contains(&n) || rest.len() < n {
                break;
            }
            let length = rest[..n].iter().fold(0usize, |size, byte| (size << 8) | usize::from(*byte));
            (length, &rest[n..])
        };
        let Some(value) = rest.get(..length) else { break };
        fields.push((*record, *dataset, value));
        bytes = &rest[length..];
    }
    fields
}

#[cfg(target_os = "linux")]
pub(crate) fn iim_text(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(text) => text.trim_end_matches('\0').to_owned(),
        Err(_) => data.iter().copied().take_while(|c| *c != 0).map(char::from).collect(),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn push_iim(out: &mut Vec<u8>, record: u8, dataset: u8, data: &[u8]) {
    out.extend_from_slice(&[0x1c, record, dataset]);
    if data.len() > 0x7fff {
        out.extend_from_slice(&[0x80, 4]);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    } else {
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    }
    out.extend_from_slice(data);
}
