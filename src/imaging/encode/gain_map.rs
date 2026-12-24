//! Gain map encoding for an SDR base and its extended linear sRGB rendition.

use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;

use super::{Encoding, Format};
use crate::imaging::{develop::srgb_to_linear, hdr, output::Rgb16};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod avif;

const OFFSET: f32 = 1.0 / 64.0;
const ISO: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

struct GainMap {
    pixels: Vec<u8>,
    // Store in thousandths of a stop so XMP and ISO use identical parameters.
    range: [i32; 2],
    headroom: i32,
}

impl GainMap {
    fn new(sdr: &Rgb16, hdr: &Rgb16) -> Self {
        let base_linear: Vec<f32> = (0..=65535)
            .map(|v| srgb_to_linear(v as f32 / 65535.0))
            .collect();
        let gain = |base: u16, bright: u16| {
            ((hdr::unpack(bright) + OFFSET) / (base_linear[usize::from(base)] + OFFSET)).log2()
        };
        let pairs = sdr
            .as_raw()
            .iter()
            .copied()
            .zip(hdr.as_raw().iter().copied());
        let (mut low, mut high, mut peak) = (0.0f32, 0.0f32, 1.0f32);
        for (base, bright) in pairs.clone() {
            let stops = gain(base, bright);
            low = low.min(stops);
            high = high.max(stops);
            peak = peak.max(hdr::unpack(bright));
        }
        let range = [
            (low * 1000.0).floor() as i32,
            ((high * 1000.0).ceil() as i32).max(1),
        ];
        let scale = 255_000.0 / (range[1] - range[0]) as f32;
        let pixels = pairs
            .map(|(base, bright)| {
                ((gain(base, bright) - range[0] as f32 / 1000.0) * scale).round() as u8
            })
            .collect();
        Self {
            pixels,
            range,
            headroom: ((peak.log2() * 1000.0).ceil() as i32).max(1),
        }
    }

    fn metadata(&self) -> Vec<u8> {
        // ISO 21496-1, version 0, use the base colour space and a shared set of
        // gain parameters for the three image channels.
        let mut data = vec![0, 0, 0, 0, 0x40];
        let values = [
            (0i32, 1i32),
            (self.headroom, 1000),
            (self.range[0], 1000),
            (self.range[1], 1000),
            (1, 1),
            (1, 64),
            (1, 64),
        ];
        for (num, den) in values {
            data.extend(num.to_be_bytes());
            data.extend(den.to_be_bytes());
        }
        data
    }

    fn xmp_description(&self) -> String {
        let min = self.range[0] as f32 / 1000.0;
        let max = self.range[1] as f32 / 1000.0;
        let capacity = self.headroom as f32 / 1000.0;
        format!(
            r#"<rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:BaseRenditionIsHDR="False" hdrgm:GainMapMin="{min}" hdrgm:GainMapMax="{max}" hdrgm:Gamma="1" hdrgm:OffsetSDR="{OFFSET}" hdrgm:OffsetHDR="{OFFSET}" hdrgm:HDRCapacityMin="0" hdrgm:HDRCapacityMax="{capacity}"/>"#
        )
    }
}

pub(crate) fn encode(
    sdr: &Rgb16,
    hdr: &Rgb16,
    settings: &Encoding,
    limit_kb: Option<u32>,
) -> Result<Vec<u8>, String> {
    let map = GainMap::new(sdr, hdr);
    match settings.format {
        Format::Jpeg => jpeg(sdr, map, settings, limit_kb),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Format::Avif => avif::encode(sdr, &map, settings),
        _ => Err("This format cannot carry an HDR gain map".into()),
    }
}

fn jpeg(
    image: &Rgb16,
    map: GainMap,
    settings: &Encoding,
    limit_kb: Option<u32>,
) -> Result<Vec<u8>, String> {
    let mut gain = Vec::new();
    JpegEncoder::new_with_quality(&mut gain, 95)
        .encode(
            &map.pixels,
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| e.to_string())?;
    let mut iso = ISO.to_vec();
    iso.extend(map.metadata());
    insert_segment(&mut gain, 0xe2, &iso)?;
    attach_xmp(&mut gain, &map.xmp_description())?;
    let gain_len = gain.len();
    let container = format!(
        r#"<rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" hdrgm:Version="1.0"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{gain_len}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description>"#
    );
    let mut iso = ISO.to_vec();
    iso.extend_from_slice(&[0, 0, 0, 0]);
    // Reserve space for the gain image, container XMP, ISO version and MP index.
    let extra = gain_len + container.len() + iso.len() + 256;
    let limit = limit_kb.map(|kb| (kb as usize).saturating_mul(1024));
    let mut base = if let Some(limit) = limit {
        super::encode_within(image, settings, limit.saturating_sub(extra))?
    } else {
        super::encode(image, settings)?
    };
    attach_xmp(&mut base, &container)?;
    insert_segment(&mut base, 0xe2, &iso)?;
    let at = header_start(&base)?;
    let mpf = mp_index(base.len(), gain_len, at)?;
    base.splice(at..at, segment(0xe2, &mpf)?);
    if limit.is_some_and(|limit| base.len() + gain_len > limit) {
        return Err("The HDR gain map cannot fit within the JPEG file size limit".into());
    }
    base.extend(gain);
    Ok(base)
}

fn segment(marker: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    let size =
        u16::try_from(payload.len() + 2).map_err(|_| "JPEG metadata exceeds its segment size")?;
    let mut segment = vec![0xff, marker];
    segment.extend(size.to_be_bytes());
    segment.extend(payload);
    Ok(segment)
}

fn header_start(jpeg: &[u8]) -> Result<usize, String> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Err("Expected a JPEG from the encoder".into());
    }
    let mut at = 2;
    // Keep the JFIF APP0 segment directly after SOI when there is one.
    while jpeg.get(at..at + 2) == Some(&[0xff, 0xe0]) {
        at = header_end(jpeg, at).ok_or("Invalid JPEG APP0 segment")?;
    }
    Ok(at)
}

fn header_end(jpeg: &[u8], at: usize) -> Option<usize> {
    let len = u16::from_be_bytes(jpeg.get(at + 2..at + 4)?.try_into().ok()?) as usize;
    (len >= 2 && at + 2 + len <= jpeg.len()).then_some(at + 2 + len)
}

fn insert_segment(jpeg: &mut Vec<u8>, marker: u8, data: &[u8]) -> Result<(), String> {
    let at = header_start(jpeg)?;
    jpeg.splice(at..at, segment(marker, data)?);
    Ok(())
}

fn attach_xmp(jpeg: &mut Vec<u8>, description: &str) -> Result<(), String> {
    let start = header_start(jpeg)?;
    let mut at = start;
    // Merge with the XMP the export encoder already wrote, keeping its metadata in the same packet.
    while let Some(&[0xff, marker @ 0xe0..=0xef]) = jpeg.get(at..at + 2) {
        let end = header_end(jpeg, at).ok_or("Invalid JPEG application segment")?;
        let payload = &jpeg[at + 4..end];
        if marker == 0xe1 && payload.starts_with(XMP) {
            let packet = std::str::from_utf8(payload).map_err(|e| e.to_string())?;
            let index = packet
                .rfind("</rdf:RDF>")
                .ok_or("Cannot add gain map to the JPEG XMP packet")?;
            let mut marked = packet.to_owned();
            marked.insert_str(index, description);
            jpeg.splice(at..end, segment(0xe1, marked.as_bytes())?);
            return Ok(());
        }
        at = end;
    }
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{description}</rdf:RDF></x:xmpmeta>"#
    );
    let mut bytes = XMP.to_vec();
    bytes.extend(packet.bytes());
    jpeg.splice(start..start, segment(0xe1, &bytes)?);
    Ok(())
}

fn mp_index(base_len: usize, gain_len: usize, at: usize) -> Result<Vec<u8>, String> {
    // APP2 marker and length, MPF signature, then a big-endian TIFF index.
    const DIRECTORY: u32 = 8;
    const ENTRIES: u32 = DIRECTORY + 2 + 3 * 12 + 4;
    const SEGMENT_SIZE: usize = 4 + 4 + ENTRIES as usize + 32;
    let tiff_at = at + 8;
    let base_size =
        u32::try_from(base_len + SEGMENT_SIZE).map_err(|_| "Primary JPEG exceeds MPF size")?;
    let gain_size = u32::try_from(gain_len).map_err(|_| "Gain map JPEG exceeds MPF size")?;
    let gain_start = base_size - tiff_at as u32;
    let mut mpf = b"MPF\0MM\0\x2a".to_vec();
    mpf.extend(DIRECTORY.to_be_bytes());
    mpf.extend(3u16.to_be_bytes());
    mpf.extend_from_slice(b"\xb0\x00\x00\x07\x00\x00\x00\x04");
    mpf.extend_from_slice(b"0100");
    mpf.extend_from_slice(b"\xb0\x01\x00\x04\x00\x00\x00\x01");
    mpf.extend(2u32.to_be_bytes());
    mpf.extend_from_slice(b"\xb0\x02\x00\x07\x00\x00\x00\x20");
    mpf.extend(ENTRIES.to_be_bytes());
    mpf.extend(0u32.to_be_bytes()); // no following IFD
    for (attribute, size, start) in [
        (0x2003_0000u32, base_size, 0u32),
        (0, gain_size, gain_start),
    ] {
        for value in [attribute, size, start, 0] {
            mpf.extend(value.to_be_bytes());
        }
    }
    Ok(mpf)
}
