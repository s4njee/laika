//! Exported files through ImageIO, and watermark text through Core Text.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{
    CFDictionary, CFDictionaryCreateMutableCopy, CFDictionaryGetValue, CFDictionaryRef, CFDictionaryRemoveValue,
    CFDictionarySetValue, CFMutableDictionaryRef,
};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::{CFURL, CFURLRef};
use core_graphics::color_space::{CGColorSpace, kCGColorSpaceAdobeRGB1998, kCGColorSpaceDisplayP3, kCGColorSpaceROMMRGB, kCGColorSpaceSRGB};
use core_graphics::data_provider::CGDataProvider;
use core_graphics::image::CGImage;

use super::{CatalogFields, Encoding, Format, MetadataOptions, MetadataScope, embed_jpeg_icc};
use crate::imaging::output::{ColorSpace, Rgb16};

type SourceRef = *const c_void;
type DestinationRef = *const c_void;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithURL(url: CFURLRef, options: CFDictionaryRef) -> SourceRef;
    fn CGImageSourceGetPrimaryImageIndex(source: SourceRef) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(source: SourceRef, index: usize, options: CFDictionaryRef) -> CFDictionaryRef;
    fn CGImageDestinationCreateWithData(data: CFTypeRef, kind: CFStringRef, count: usize, options: CFDictionaryRef) -> DestinationRef;
    fn CGImageDestinationAddImage(dest: DestinationRef, image: *const c_void, properties: CFDictionaryRef);
    fn CGImageDestinationFinalize(dest: DestinationRef) -> bool;

    static kCGImageDestinationLossyCompressionQuality: CFStringRef;
    static kCGImagePropertyOrientation: CFStringRef;
    static kCGImagePropertyExifDictionary: CFStringRef;
    static kCGImagePropertyExifAuxDictionary: CFStringRef;
    static kCGImagePropertyTIFFDictionary: CFStringRef;
    static kCGImagePropertyGPSDictionary: CFStringRef;
    static kCGImagePropertyIPTCDictionary: CFStringRef;
    static kCGImagePropertyTIFFOrientation: CFStringRef;
    static kCGImagePropertyTIFFMake: CFStringRef;
    static kCGImagePropertyTIFFModel: CFStringRef;
    static kCGImagePropertyTIFFSoftware: CFStringRef;
    static kCGImagePropertyTIFFArtist: CFStringRef;
    static kCGImagePropertyTIFFCopyright: CFStringRef;
    static kCGImagePropertyExifDateTimeOriginal: CFStringRef;
    static kCGImagePropertyExifDateTimeDigitized: CFStringRef;
    static kCGImagePropertyExifCameraOwnerName: CFStringRef;
    static kCGImagePropertyExifBodySerialNumber: CFStringRef;
    static kCGImagePropertyExifLensSerialNumber: CFStringRef;
    static kCGImagePropertyIPTCObjectName: CFStringRef;
    static kCGImagePropertyIPTCCaptionAbstract: CFStringRef;
    static kCGImagePropertyIPTCKeywords: CFStringRef;
    static kCGImagePropertyIPTCStarRating: CFStringRef;
    static kCGImagePropertyIPTCCopyrightNotice: CFStringRef;
    static kCGImagePropertyIPTCByline: CFStringRef;
    static kCGImagePropertyIPTCCity: CFStringRef;
    static kCGImagePropertyIPTCSubLocation: CFStringRef;
    static kCGImagePropertyIPTCProvinceState: CFStringRef;
    static kCGImagePropertyIPTCCountryPrimaryLocationName: CFStringRef;
    static kCGImagePropertyIPTCCountryPrimaryLocationCode: CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCopyICCData(space: *const c_void) -> CFDataRef;
}

fn uti(format: Format) -> &'static str {
    match format {
        Format::Jpeg => "public.jpeg",
        Format::Png => "public.png",
        Format::Tiff => "public.tiff",
    }
}

fn get(dict: CFDictionaryRef, k: CFStringRef) -> Option<CFType> {
    unsafe {
        let v = CFDictionaryGetValue(dict, k as *const c_void);
        (!v.is_null()).then(|| CFType::wrap_under_get_rule(v))
    }
}

struct Mutable(CFMutableDictionaryRef);

impl Mutable {
    fn copy_of(dict: CFDictionaryRef) -> Self {
        Mutable(unsafe { CFDictionaryCreateMutableCopy(std::ptr::null(), 0, dict) })
    }

    fn empty() -> Self {
        let empty = CFDictionary::<CFString, CFType>::from_CFType_pairs(&[]);
        Self::copy_of(empty.as_concrete_TypeRef())
    }

    fn set(&self, k: CFStringRef, v: CFTypeRef) {
        unsafe { CFDictionarySetValue(self.0, k as *const c_void, v) }
    }

    fn remove(&self, k: CFStringRef) {
        unsafe { CFDictionaryRemoveValue(self.0, k as *const c_void) }
    }

    fn get(&self, k: CFStringRef) -> Option<CFType> {
        get(self.0 as CFDictionaryRef, k)
    }

    fn into_dictionary(self) -> CFDictionary {
        unsafe { CFDictionary::wrap_under_create_rule(self.0 as CFDictionaryRef) }
    }
}

/// The original's properties (EXIF, TIFF, GPS, IPTC...), if it has a readable image.
fn source_properties(path: &Path) -> Option<CFDictionary> {
    let url = CFURL::from_path(path, false)?;
    unsafe {
        let src = CGImageSourceCreateWithURL(url.as_concrete_TypeRef(), std::ptr::null());
        if src.is_null() {
            return None;
        }
        let src = CFType::wrap_under_create_rule(src as CFTypeRef);
        let index = CGImageSourceGetPrimaryImageIndex(src.as_CFTypeRef());
        let props = CGImageSourceCopyPropertiesAtIndex(src.as_CFTypeRef(), index, std::ptr::null());
        (!props.is_null()).then(|| CFDictionary::wrap_under_create_rule(props))
    }
}

/// The properties an export is written with: the original's metadata as `options` allows,
/// the catalog's title, caption, keywords and rating, and upright orientation (the pixels are
/// already turned).
fn export_properties(source: Option<&Path>, options: &MetadataOptions, fields: &CatalogFields, quality: Option<f32>) -> CFDictionary {
    let out = Mutable::empty();
    let props = source.and_then(source_properties);
    let sub = |k: CFStringRef| -> Option<Mutable> {
        let props = props.as_ref()?;
        let v = get(props.as_concrete_TypeRef(), k)?;
        v.downcast::<CFDictionary>().map(|d| Mutable::copy_of(d.as_concrete_TypeRef()))
    };
    unsafe {
        let (exif, tiff, gps, aux) = (
            sub(kCGImagePropertyExifDictionary),
            sub(kCGImagePropertyTIFFDictionary),
            sub(kCGImagePropertyGPSDictionary),
            sub(kCGImagePropertyExifAuxDictionary),
        );
        let iptc = sub(kCGImagePropertyIPTCDictionary).unwrap_or_else(Mutable::empty);
        let tiff = tiff.unwrap_or_else(Mutable::empty);
        let one = CFNumber::from(1i32);
        tiff.set(kCGImagePropertyTIFFOrientation, one.as_CFTypeRef());
        tiff.set(kCGImagePropertyTIFFSoftware, CFString::new("Laika").as_CFTypeRef());
        match options.scope {
            MetadataScope::All => {
                if let Some(exif) = &exif {
                    out.set(kCGImagePropertyExifDictionary, exif.0 as CFTypeRef);
                }
                if let Some(aux) = &aux {
                    out.set(kCGImagePropertyExifAuxDictionary, aux.0 as CFTypeRef);
                }
            }
            MetadataScope::AllExceptCamera => {
                // Keep when it was taken; drop how and with what.
                let dates = Mutable::empty();
                for k in [kCGImagePropertyExifDateTimeOriginal, kCGImagePropertyExifDateTimeDigitized] {
                    if let Some(v) = exif.as_ref().and_then(|e| e.get(k)) {
                        dates.set(k, v.as_CFTypeRef());
                    }
                }
                out.set(kCGImagePropertyExifDictionary, dates.0 as CFTypeRef);
                tiff.remove(kCGImagePropertyTIFFMake);
                tiff.remove(kCGImagePropertyTIFFModel);
            }
            MetadataScope::CopyrightOnly => {}
        }
        if options.scope == MetadataScope::CopyrightOnly {
            let copyright = Mutable::empty();
            if let Some(v) = tiff.get(kCGImagePropertyTIFFCopyright) {
                copyright.set(kCGImagePropertyTIFFCopyright, v.as_CFTypeRef());
            }
            copyright.set(kCGImagePropertyTIFFOrientation, one.as_CFTypeRef());
            out.set(kCGImagePropertyTIFFDictionary, copyright.0 as CFTypeRef);
            let notice = Mutable::empty();
            if let Some(v) = iptc.get(kCGImagePropertyIPTCCopyrightNotice) {
                notice.set(kCGImagePropertyIPTCCopyrightNotice, v.as_CFTypeRef());
            }
            out.set(kCGImagePropertyIPTCDictionary, notice.0 as CFTypeRef);
        } else {
            if !options.strip_location
                && let Some(gps) = &gps
            {
                out.set(kCGImagePropertyGPSDictionary, gps.0 as CFTypeRef);
            }
            if options.strip_location {
                for k in [
                    kCGImagePropertyIPTCCity,
                    kCGImagePropertyIPTCSubLocation,
                    kCGImagePropertyIPTCProvinceState,
                    kCGImagePropertyIPTCCountryPrimaryLocationName,
                    kCGImagePropertyIPTCCountryPrimaryLocationCode,
                ] {
                    iptc.remove(k);
                }
            }
            if options.strip_personal {
                if let Some(exif) = out.get(kCGImagePropertyExifDictionary).and_then(|e| e.downcast::<CFDictionary>()) {
                    let exif = Mutable::copy_of(exif.as_concrete_TypeRef());
                    for k in [kCGImagePropertyExifCameraOwnerName, kCGImagePropertyExifBodySerialNumber, kCGImagePropertyExifLensSerialNumber] {
                        exif.remove(k);
                    }
                    out.set(kCGImagePropertyExifDictionary, exif.0 as CFTypeRef);
                }
                out.remove(kCGImagePropertyExifAuxDictionary);
                tiff.remove(kCGImagePropertyTIFFArtist);
                iptc.remove(kCGImagePropertyIPTCByline);
            }
            // The catalog's own description of the photo.
            if !fields.title.is_empty() {
                iptc.set(kCGImagePropertyIPTCObjectName, CFString::new(&fields.title).as_CFTypeRef());
            }
            if !fields.caption.is_empty() {
                iptc.set(kCGImagePropertyIPTCCaptionAbstract, CFString::new(&fields.caption).as_CFTypeRef());
            }
            if !fields.keywords.is_empty() {
                let words: Vec<CFString> = fields.keywords.iter().map(|k| CFString::new(k)).collect();
                iptc.set(kCGImagePropertyIPTCKeywords, CFArray::from_CFTypes(&words).as_CFTypeRef());
            }
            if fields.rating > 0 {
                iptc.set(kCGImagePropertyIPTCStarRating, CFNumber::from(fields.rating as i32).as_CFTypeRef());
            }
            out.set(kCGImagePropertyTIFFDictionary, tiff.0 as CFTypeRef);
            out.set(kCGImagePropertyIPTCDictionary, iptc.0 as CFTypeRef);
        }
        out.set(kCGImagePropertyOrientation, one.as_CFTypeRef());
        if let Some(q) = quality {
            out.set(kCGImageDestinationLossyCompressionQuality, CFNumber::from(q as f64).as_CFTypeRef());
        }
        // The sub-dictionaries were copied in (retained); release ours.
        for m in [exif, gps, aux].into_iter().flatten().chain([iptc, tiff]) {
            drop(m.into_dictionary());
        }
    }
    out.into_dictionary()
}

fn color_space(space: ColorSpace) -> Result<CGColorSpace, String> {
    let name = unsafe {
        match space {
            ColorSpace::Srgb => kCGColorSpaceSRGB,
            ColorSpace::DisplayP3 => kCGColorSpaceDisplayP3,
            ColorSpace::AdobeRgb => kCGColorSpaceAdobeRGB1998,
            ColorSpace::ProPhoto => kCGColorSpaceROMMRGB,
        }
    };
    CGColorSpace::create_with_name(name).ok_or_else(|| "colour space unavailable".to_string())
}

pub fn encode(image: &Rgb16, e: &Encoding) -> Result<Vec<u8>, String> {
    let (w, h) = image.dimensions();
    let deep = e.sixteen_bit && e.format.allows_16_bit();
    let bytes: Vec<u8> = if deep {
        image.as_raw().iter().flat_map(|v| v.to_le_bytes()).collect()
    } else {
        image.as_raw().iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect()
    };
    let (bpc, bpp, row) = if deep { (16, 48, w as usize * 6) } else { (8, 24, w as usize * 3) };
    // 16-bit samples are little-endian; 8-bit need no order.
    let info = if deep { 1 << 12 } else { 0 };
    let provider = CGDataProvider::from_buffer(Arc::new(bytes));
    let space = color_space(e.space)?;
    let cg = CGImage::new(w as usize, h as usize, bpc, bpp, row, &space, info, &provider, false, 0);
    let quality = (e.format == Format::Jpeg).then_some(e.quality.clamp(0.0, 1.0));
    let properties = export_properties(e.source, &e.metadata, &e.fields, quality);
    unsafe {
        let data = CFType::wrap_under_create_rule(core_foundation::data::CFDataCreateMutable(std::ptr::null(), 0) as CFTypeRef);
        let dest = CGImageDestinationCreateWithData(
            data.as_CFTypeRef(),
            CFString::new(uti(e.format)).as_concrete_TypeRef(),
            1,
            std::ptr::null(),
        );
        if dest.is_null() {
            return Err("ImageIO can't write this format".into());
        }
        let dest = CFType::wrap_under_create_rule(dest as CFTypeRef);
        CGImageDestinationAddImage(dest.as_CFTypeRef(), foreign_types::ForeignType::as_ptr(&cg) as *const c_void, properties.as_concrete_TypeRef());
        if !CGImageDestinationFinalize(dest.as_CFTypeRef()) {
            return Err("ImageIO couldn't finish the file".into());
        }
        let data = CFData::wrap_under_get_rule(data.as_CFTypeRef() as CFDataRef);
        let bytes = data.bytes().to_vec();
        // ImageIO leaves sRGB JPEGs untagged (sRGB being the assumed default); embed it anyway,
        // as Lightroom does, so every viewer reads the colours the same.
        if e.format == Format::Jpeg && e.space == ColorSpace::Srgb {
            let icc = CGColorSpaceCopyICCData(foreign_types::ForeignType::as_ptr(&space) as *const c_void);
            if !icc.is_null() {
                let icc = CFData::wrap_under_create_rule(icc);
                return Ok(embed_jpeg_icc(bytes, icc.bytes()));
            }
        }
        Ok(bytes)
    }
}

pub fn render_text(text: &str, size: f32) -> image::RgbaImage {
    use core_foundation::attributed_string::CFMutableAttributedString;
    use core_foundation::base::CFRange;
    use core_graphics::base::kCGImageAlphaPremultipliedLast;
    use core_graphics::context::CGContext;
    use core_text::line::CTLine;
    use core_text::string_attributes::{kCTFontAttributeName, kCTForegroundColorFromContextAttributeName};

    let font = core_text::font::new_from_name("Helvetica Neue", size as f64)
        .or_else(|_| core_text::font::new_from_name("Helvetica", size as f64))
        .expect("a system font");
    let mut string = CFMutableAttributedString::new();
    string.replace_str(&CFString::new(text), CFRange::init(0, 0));
    let range = CFRange::init(0, string.char_len());
    unsafe {
        string.set_attribute(range, kCTFontAttributeName, &font);
        string.set_attribute(range, kCTForegroundColorFromContextAttributeName, &core_foundation::boolean::CFBoolean::true_value());
    }
    let line = CTLine::new_with_attributed_string(string.as_concrete_TypeRef());
    let bounds = line.get_typographic_bounds();
    let (w, h) = ((bounds.width.ceil() as usize + 4).max(1), ((bounds.ascent + bounds.descent).ceil() as usize + 4).max(1));
    let space = CGColorSpace::create_device_rgb();
    let mut context = CGContext::create_bitmap_context(None, w, h, 8, w * 4, &space, kCGImageAlphaPremultipliedLast);
    context.set_rgb_fill_color(1.0, 1.0, 1.0, 1.0);
    context.set_should_antialias(true);
    context.set_text_position(2.0, bounds.descent + 2.0);
    line.draw(&context);
    // Premultiplied white: alpha equals each colour channel, so un-premultiply to white.
    let pixels = context.data().to_vec();
    image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let a = pixels[(y as usize * w + x as usize) * 4 + 3];
        image::Rgba([255, 255, 255, a])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn options() -> MetadataOptions {
        MetadataOptions { scope: MetadataScope::All, strip_location: true, strip_personal: true }
    }

    /// A JPEG with GPS (made with exiftool) exports with its date and catalog title, no GPS,
    /// and an embedded sRGB profile; a 16-bit TIFF in Adobe RGB keeps its depth and profile.
    #[test]
    #[ignore]
    fn writes_profiles_and_strips_location() {
        let dir = std::env::temp_dir().join(format!("laika-encode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.jpg");
        image::RgbImage::from_pixel(64, 48, Rgb([120, 90, 60])).save(&source).unwrap();
        let ok = std::process::Command::new("exiftool")
            .args(["-overwrite_original", "-GPSLatitude=64.1", "-GPSLatitudeRef=N", "-GPSLongitude=21.9", "-GPSLongitudeRef=W", "-DateTimeOriginal=2026:09:28 19:00:00", "-SerialNumber=12345"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(ok.success());
        let img = Rgb16::from_pixel(64, 48, Rgb([40000, 30000, 20000]));
        let fields = CatalogFields { title: "Lagoon".into(), keywords: vec!["ice".into()], rating: 4, ..Default::default() };
        let jpeg = encode(&img, &Encoding { format: Format::Jpeg, quality: 0.8, sixteen_bit: false, space: ColorSpace::Srgb, source: Some(&source), metadata: options(), fields: fields.clone() }).unwrap();
        let out = dir.join("out.jpg");
        std::fs::write(&out, jpeg).unwrap();
        let tags = String::from_utf8(
            std::process::Command::new("exiftool").args(["-s", "-GPSLatitude", "-DateTimeOriginal", "-ObjectName", "-ProfileDescription", "-SerialNumber"]).arg(&out).output().unwrap().stdout,
        )
        .unwrap();
        println!("{tags}");
        assert!(!tags.contains("GPSLatitude") && !tags.contains("12345"), "{tags}");
        assert!(tags.contains("2026:09:28") && tags.contains("Lagoon") && tags.contains("sRGB"), "{tags}");
        let tiff = encode(&img, &Encoding { format: Format::Tiff, quality: 1.0, sixteen_bit: true, space: ColorSpace::AdobeRgb, source: Some(&source), metadata: options(), fields }).unwrap();
        let out = dir.join("out.tif");
        std::fs::write(&out, tiff).unwrap();
        let tags = String::from_utf8(std::process::Command::new("exiftool").args(["-s", "-BitsPerSample", "-ProfileDescription"]).arg(&out).output().unwrap().stdout).unwrap();
        println!("{tags}");
        assert!(tags.contains("16 16 16") && tags.contains("Adobe RGB"), "{tags}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn text_renders() {
        let mark = render_text("© Laika", 40.0);
        assert!(mark.width() > 100 && mark.height() >= 40);
        assert!(mark.pixels().any(|p| p[3] > 200) && mark.pixels().any(|p| p[3] == 0));
    }
}
