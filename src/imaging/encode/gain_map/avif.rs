//! AVIF tone-map derived item. The existing AVIF encoder supplies the two AV1 items.

use image::codecs::avif::AvifEncoder;
use image::{ExtendedColorType, ImageEncoder};

use super::{Encoding, GainMap, Rgb16};
use crate::imaging::encode::portable_metadata;

const BASE: u16 = 1;
const GAIN: u16 = 2;
const TONE_MAP: u16 = 3;
const EXIF: u16 = 4;
const MAX_FILE: usize = u32::MAX as usize;

pub(super) fn encode(base: &Rgb16, map: &GainMap, settings: &Encoding) -> Result<Vec<u8>, String> {
    let (width, height) = base.dimensions();
    let base_rgb: Vec<u8> = base
        .as_raw()
        .iter()
        .map(|&value| ((u32::from(value) + 128) / 257) as u8)
        .collect();
    let base_file = encode_avif(
        &base_rgb,
        width,
        height,
        (settings.quality * 100.0).round() as u8,
    )?;
    let gain_file = encode_avif(&map.pixels, width, height, 96)?;
    let base = item(&base_file)?;
    let gain = item(&gain_file)?;
    let metadata = portable_metadata::collect(settings, (width, height))?;
    let mut exif = Vec::new();
    if !metadata.exif.is_empty() {
        exif.extend(0u32.to_be_bytes()); // offset from the end of this field to the TIFF header
        exif.extend(&metadata.exif);
    }
    let mut tone_map = vec![0]; // ToneMapImage version, followed by ISO 21496-1 parameters
    tone_map.extend(map.metadata());
    let mut items = vec![
        (BASE, base.payload),
        (GAIN, gain.payload),
        (TONE_MAP, tone_map.as_slice()),
    ];
    if !exif.is_empty() {
        items.push((EXIF, &exif));
    }
    let ftyp = atom(b"ftyp", b"avif\0\0\0\0mif1miaftmap");
    let payload_len: usize = items.iter().map(|(_, bytes)| bytes.len()).sum();
    if payload_len > MAX_FILE - 65536 {
        return Err("The AVIF and its gain map exceed the container size limit".into());
    }
    let placeholder = meta(&base, &gain, &items, 0);
    let payload_start = (ftyp.len() + placeholder.len() + 8) as u32;
    let mut output = Vec::with_capacity(payload_start as usize + payload_len);
    output.extend(ftyp);
    output.extend(meta(&base, &gain, &items, payload_start));
    output.extend((payload_len as u32 + 8).to_be_bytes());
    output.extend(b"mdat");
    for (_, bytes) in items {
        output.extend(bytes);
    }
    Ok(output)
}

fn encode_avif(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    AvifEncoder::new_with_speed_quality(&mut out, 8, quality.max(1))
        .write_image(rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|error| error.to_string())?;
    Ok(out)
}

struct Av1Item<'a> {
    payload: &'a [u8],
    spatial_extent: &'a [u8],
    av1_configuration: &'a [u8],
    pixel_info: &'a [u8],
    colour: Option<&'a [u8]>,
}

/// The encoder receives RGB with no alpha or metadata and emits one AV1 sample in mdat.
fn item(file: &[u8]) -> Result<Av1Item<'_>, String> {
    let malformed = "The AVIF encoder returned an unexpected container";
    let header = find(file, b"meta")
        .and_then(|body| body.get(4..))
        .ok_or(malformed)?;
    let properties = find(header, b"iprp")
        .and_then(|box_| find(box_, b"ipco"))
        .ok_or(malformed)?;
    Ok(Av1Item {
        payload: find(file, b"mdat").ok_or(malformed)?,
        spatial_extent: find(properties, b"ispe").ok_or(malformed)?,
        av1_configuration: find(properties, b"av1C").ok_or(malformed)?,
        pixel_info: find(properties, b"pixi").ok_or(malformed)?,
        colour: find(properties, b"colr"),
    })
}

fn find<'a>(mut boxes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    while let Some(header) = boxes.get(..8) {
        let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        if size < 8 {
            return None;
        }
        if &header[4..] == kind {
            return boxes.get(8..size);
        }
        boxes = boxes.get(size..)?;
    }
    None
}

fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + data.len());
    out.extend((8 + data.len() as u32).to_be_bytes());
    out.extend(kind);
    out.extend(data);
    out
}

fn full(kind: &[u8; 4], version_and_flags: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut content = version_and_flags.to_vec();
    content.extend(data);
    atom(kind, &content)
}

fn meta(base: &Av1Item, gain: &Av1Item, items: &[(u16, &[u8])], payload_start: u32) -> Vec<u8> {
    let mut header = full(b"hdlr", [0; 4], b"\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0");
    header.extend(full(b"pitm", [0; 4], &BASE.to_be_bytes()));
    let mut locations = vec![0x44, 0]; // 32-bit offsets and lengths, no base offset
    let count = (items.len() as u16).to_be_bytes();
    locations.extend(count);
    let mut offset = payload_start;
    let mut information = count.to_vec();
    for &(id, bytes) in items {
        locations.extend(id.to_be_bytes());
        locations.extend(0u16.to_be_bytes()); // data reference: this file
        locations.extend(1u16.to_be_bytes()); // one extent
        locations.extend(offset.to_be_bytes());
        locations.extend((bytes.len() as u32).to_be_bytes());
        offset += bytes.len() as u32;

        let mut entry = id.to_be_bytes().to_vec();
        entry.extend(0u16.to_be_bytes()); // no protection
        entry.extend(match id {
            TONE_MAP => b"tmap",
            EXIF => b"Exif",
            _ => b"av01",
        });
        entry.push(0); // empty item name
        information.extend(full(b"infe", [2, 0, 0, u8::from(id == GAIN)], &entry));
    }
    header.extend(full(b"iloc", [0; 4], &locations));
    header.extend(full(b"iinf", [0; 4], &information));

    let mut refs = reference(b"dimg", TONE_MAP, &[BASE, GAIN]);
    if items.iter().any(|(id, _)| *id == EXIF) {
        refs.extend(reference(b"cdsc", EXIF, &[BASE]));
    }
    header.extend(full(b"iref", [0; 4], &refs));
    header.extend(image_properties(base, gain));
    let mut alternates = Vec::new();
    // The group ID is distinct from all item IDs. The HDR rendition is listed first.
    for value in [5, 2, u32::from(TONE_MAP), u32::from(BASE)] {
        alternates.extend(value.to_be_bytes());
    }
    header.extend(atom(b"grpl", &full(b"altr", [0; 4], &alternates)));
    full(b"meta", [0; 4], &header)
}

fn reference(kind: &[u8; 4], from: u16, to: &[u16]) -> Vec<u8> {
    let mut data = from.to_be_bytes().to_vec();
    data.extend((to.len() as u16).to_be_bytes());
    for id in to {
        data.extend(id.to_be_bytes());
    }
    atom(kind, &data)
}

fn image_properties(base: &Av1Item, gain: &Av1Item) -> Vec<u8> {
    let mut properties = Vec::new();
    let mut property = 0u8;
    let mut add = |kind, data, essential| {
        property += 1;
        properties.extend(atom(kind, data));
        property | if essential { 0x80 } else { 0 }
    };
    let mut associations = 3u32.to_be_bytes().to_vec();
    for (id, item) in [(BASE, base), (GAIN, gain)] {
        let mut links = vec![
            add(b"ispe", item.spatial_extent, false),
            add(b"av1C", item.av1_configuration, true),
            add(b"pixi", item.pixel_info, false),
        ];
        if let Some(colour) = item.colour {
            links.push(add(b"colr", colour, false));
        }
        associate(&mut associations, id, &links);
    }
    let tone_map = [
        add(b"ispe", base.spatial_extent, false),
        add(b"pixi", b"\0\0\0\0\x03\x0a\x0a\x0a", false),
        // CICP: BT.709 primaries, PQ HDR transfer, RGB, full range.
        add(b"colr", b"nclx\0\x01\0\x10\0\0\x80", false),
    ];
    associate(&mut associations, TONE_MAP, &tone_map);
    let mut iprp = atom(b"ipco", &properties);
    iprp.extend(full(b"ipma", [0; 4], &associations));
    atom(b"iprp", &iprp)
}

fn associate(out: &mut Vec<u8>, id: u16, properties: &[u8]) {
    out.extend(id.to_be_bytes());
    out.push(properties.len() as u8);
    out.extend(properties);
}
