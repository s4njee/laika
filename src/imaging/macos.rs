//! Image decoding on macOS through Apple's ImageIO framework.
//!
//! Handles everything ImageIO understands (HEIC/HEIF, JPEG, PNG, TIFF, DNG and camera RAW, ...).
//! Output is always 8-bit sRGB with the EXIF orientation applied: pixels are colour-managed by
//! drawing the decoded `CGImage` into an sRGB `CGBitmapContext`, so Display P3 (or any other
//! tagged) sources are converted correctly.
//!
//! An 8-bit sRGB bitmap cuts off what sRGB can't hold and rounds what it can to 256 levels. For
//! a file that holds more (a colour space wider than sRGB, or samples deeper than 8 bits)
//! [`decode_wide`] draws the same image a second time into a float bitmap in extended linear
//! sRGB, where a colour outside sRGB keeps a channel below 0 or above 1.
//!
//! Thread safety: every call creates its own `CGImageSource`, `CGImage`, colour space and bitmap
//! context and never shares them with another call, so the functions here can be called
//! concurrently from any number of background threads. (The float pass draws its one `CGImage`
//! from several threads of its own, each into its own context.) Each call also runs inside its own Objective-C autorelease pool
//! so objects ImageIO autoreleases internally (HEIC/RAW decoding goes through Objective-C code)
//! are freed promptly even on long-lived worker threads that have no pool of their own.

use std::ffi::c_void;
use std::path::Path;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryGetValue, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::{CFURL, CFURLRef};
use core_graphics::base::{kCGBitmapByteOrder32Big, kCGBitmapByteOrder32Host, kCGImageAlphaPremultipliedLast};
use core_graphics::color_space::{CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceSRGB};
use core_graphics::context::{CGContext, CGInterpolationQuality};
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_graphics::image::CGImage;
use core_graphics::sys::{CGColorSpaceRef, CGContextRef, CGImageRef};
use foreign_types::ForeignType;

/// 8-bit sRGB pixels, 3 bytes per pixel, row-major, EXIF orientation already applied.
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    /// The same pixels as light, for a file that holds more than `rgb` can: extended linear
    /// sRGB, 3 floats per pixel, not clamped. Only [`decode_wide`] fills it in.
    pub linear: Option<Vec<f32>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CameraInfo {
    pub iso: Option<f64>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub focal_length: Option<f64>,
    /// The focal length on a 36 × 24 mm frame, and the subject distance in metres.
    pub focal_length_35: Option<f64>,
    pub subject_distance: Option<f64>,
    pub lens_model: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    /// EXIF DateTimeOriginal as written, e.g. "2026:09:28 19:00:12".
    pub date_time_original: Option<String>,
    pub capture_time: Option<crate::capture_time::CaptureTime>,
    /// Latitude and longitude in degrees (south and west negative).
    pub gps: Option<(f64, f64)>,
    pub gps_altitude: Option<f64>,
    pub gps_direction: Option<f64>,
}

// ---------------------------------------------------------------------------------------------
// FFI
// ---------------------------------------------------------------------------------------------

/// `CGImageSourceRef` (a CFType).
type CGImageSourceRef = *const c_void;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithURL(url: CFURLRef, options: CFDictionaryRef) -> CGImageSourceRef;
    fn CGImageSourceGetType(isrc: CGImageSourceRef) -> CFStringRef;
    fn CGImageSourceGetCount(isrc: CGImageSourceRef) -> usize;
    fn CGImageSourceGetPrimaryImageIndex(isrc: CGImageSourceRef) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(
        isrc: CGImageSourceRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CFDictionaryRef;
    fn CGImageSourceCreateThumbnailAtIndex(
        isrc: CGImageSourceRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CGImageRef;
    fn CGImageSourceCreateImageAtIndex(
        isrc: CGImageSourceRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CGImageRef;

    static kCGImageSourceShouldCache: CFStringRef;
    static kCGImageSourceShouldCacheImmediately: CFStringRef;
    static kCGImageSourceCreateThumbnailFromImageAlways: CFStringRef;
    static kCGImageSourceCreateThumbnailWithTransform: CFStringRef;
    static kCGImageSourceThumbnailMaxPixelSize: CFStringRef;

    static kCGImagePropertyPixelWidth: CFStringRef;
    static kCGImagePropertyPixelHeight: CFStringRef;
    static kCGImagePropertyOrientation: CFStringRef;

    static kCGImagePropertyExifDictionary: CFStringRef;
    static kCGImagePropertyExifISOSpeedRatings: CFStringRef;
    static kCGImagePropertyExifFNumber: CFStringRef;
    static kCGImagePropertyExifExposureTime: CFStringRef;
    static kCGImagePropertyExifFocalLength: CFStringRef;
    static kCGImagePropertyExifFocalLenIn35mmFilm: CFStringRef;
    static kCGImagePropertyExifSubjectDistance: CFStringRef;
    static kCGImagePropertyExifLensModel: CFStringRef;
    static kCGImagePropertyExifDateTimeOriginal: CFStringRef;
    static kCGImagePropertyExifOffsetTimeOriginal: CFStringRef;
    static kCGImagePropertyExifAuxDictionary: CFStringRef;
    static kCGImagePropertyExifAuxLensModel: CFStringRef;
    static kCGImagePropertyTIFFDictionary: CFStringRef;
    static kCGImagePropertyTIFFMake: CFStringRef;
    static kCGImagePropertyTIFFModel: CFStringRef;
    static kCGImagePropertyGPSDictionary: CFStringRef;
    static kCGImagePropertyGPSLatitude: CFStringRef;
    static kCGImagePropertyGPSLatitudeRef: CFStringRef;
    static kCGImagePropertyGPSLongitude: CFStringRef;
    static kCGImagePropertyGPSLongitudeRef: CFStringRef;
    static kCGImagePropertyGPSAltitude: CFStringRef;
    static kCGImagePropertyGPSAltitudeRef: CFStringRef;
    static kCGImagePropertyGPSImgDirection: CFStringRef;
    static kCGImagePropertyGPSDateStamp: CFStringRef;
    static kCGImagePropertyGPSTimeStamp: CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    // Declared here (rather than using `CGContext::create_bitmap_context`) because that wrapper
    // panics on failure; we want an `Err` instead.
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;

    // Borrowed from the image (get rule); null for an image mask.
    fn CGImageGetColorSpace(image: CGImageRef) -> CGColorSpaceRef;
    fn CGColorSpaceGetModel(space: CGColorSpaceRef) -> i32;
    fn CGColorSpaceIsWideGamutRGB(space: CGColorSpaceRef) -> bool;
    // Copy rule; null for a space Core Graphics has no name for.
    fn CGColorSpaceCopyName(space: CGColorSpaceRef) -> CFStringRef;
    fn CGColorCreate(space: CGColorSpaceRef, components: *const f64) -> CGColorRef;
    fn CGColorCreateCopyByMatchingToColorSpace(
        space: CGColorSpaceRef,
        intent: i32,
        color: CGColorRef,
        options: CFDictionaryRef,
    ) -> CGColorRef;
    fn CGColorGetNumberOfComponents(color: CGColorRef) -> usize;
    fn CGColorGetComponents(color: CGColorRef) -> *const f64;
    fn CGColorRelease(color: CGColorRef);
}

/// `CGColorRef` (a CFType).
type CGColorRef = *const c_void;

/// `kCGBitmapFloatComponents`: the bitmap's components are floats.
const FLOAT_COMPONENTS: u32 = 1 << 8;
/// `kCGColorSpaceModelRGB`.
const MODEL_RGB: i32 = 1;
/// `kCGRenderingIntentDefault`.
const INTENT_DEFAULT: i32 = 0;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

/// RAII autorelease pool. `!Send` (raw pointer field), so it is always popped on the thread that
/// pushed it; scoped guards are dropped in LIFO order.
struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    fn new() -> Self {
        // SAFETY: plain runtime call, balanced by the pop in Drop.
        AutoreleasePool(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        // SAFETY: token came from objc_autoreleasePoolPush on this thread.
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

/// Borrow one of the framework's constant CFStrings (get rule: retained by the wrapper, released
/// on drop, the constant itself is immortal).
fn key(k: CFStringRef) -> CFString {
    // SAFETY: framework constants are valid, immutable CFStrings.
    unsafe { CFString::wrap_under_get_rule(k) }
}

// ---------------------------------------------------------------------------------------------
// Image source + property helpers
// ---------------------------------------------------------------------------------------------

/// An opened `CGImageSource` plus the index of its primary image.
struct Source {
    src: CFType,
    index: usize,
}

impl Source {
    fn as_ptr(&self) -> CGImageSourceRef {
        self.src.as_CFTypeRef()
    }

    /// Properties of the primary image (copy rule).
    fn properties(&self) -> Option<CFDictionary> {
        let opts = CFDictionary::from_CFType_pairs(&[(
            key(unsafe { kCGImageSourceShouldCache }),
            CFBoolean::false_value().as_CFType(),
        )]);
        // SAFETY: valid source; result follows the copy rule.
        let p = unsafe {
            CGImageSourceCopyPropertiesAtIndex(self.as_ptr(), self.index, opts.as_concrete_TypeRef())
        };
        if p.is_null() {
            None
        } else {
            Some(unsafe { CFDictionary::wrap_under_create_rule(p) })
        }
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn open(path: &Path) -> Result<Source, String> {
    let name = display_name(path);
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => return Err(format!("Couldn't read {name}: it is a folder")),
        Ok(_) => {}
        Err(e) => {
            let why = match e.kind() {
                std::io::ErrorKind::NotFound => "file not found".to_string(),
                std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
                _ => e.to_string(),
            };
            return Err(format!("Couldn't read {name}: {why}"));
        }
    }
    let unsupported = || format!("Couldn't read {name}: unsupported or damaged file");
    let url = CFURL::from_path(path, false).ok_or_else(unsupported)?;
    // SAFETY: valid URL, null options; result follows the create rule.
    let raw = unsafe { CGImageSourceCreateWithURL(url.as_concrete_TypeRef(), std::ptr::null()) };
    if raw.is_null() {
        return Err(unsupported());
    }
    let src = unsafe { CFType::wrap_under_create_rule(raw as CFTypeRef) };
    let ptr = src.as_CFTypeRef();
    // SAFETY: valid source. GetType returns a borrowed string (null = unrecognised format).
    let (ty, count) = unsafe { (CGImageSourceGetType(ptr), CGImageSourceGetCount(ptr)) };
    if ty.is_null() || count == 0 {
        return Err(unsupported());
    }
    let primary = unsafe { CGImageSourceGetPrimaryImageIndex(ptr) };
    let index = if primary < count { primary } else { 0 };
    Ok(Source { src, index })
}

/// Display pixels and full dimensions for an encoded export held in memory.
pub(crate) fn encoded_thumbnail(bytes: &[u8], edge: u32) -> Option<((u32, u32), Decoded)> {
    let _pool = AutoreleasePool::new();
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(data: CFDataRef, options: CFDictionaryRef) -> CGImageSourceRef;
    }
    let data = CFData::from_buffer(bytes);
    // SAFETY: the data is alive, and ImageIO's non-null result is owned.
    let raw = unsafe { CGImageSourceCreateWithData(data.as_concrete_TypeRef(), std::ptr::null()) };
    if raw.is_null() {
        return None;
    }
    let source = Source { src: unsafe { CFType::wrap_under_create_rule(raw as CFTypeRef) }, index: 0 };
    let (w, h, orientation) = raw_geometry(&source.properties()?)?;
    let image = thumbnail(&source, Some(edge))?;
    let (width, height) = (image.width(), image.height());
    let rgb = render(&image, width, height).ok()?;
    Some((oriented(w, h, orientation), Decoded {
        width: width as u32, height: height as u32, rgb, linear: None,
    }))
}

/// Look up `k` in `dict` (get rule).
fn get(dict: &CFDictionary, k: CFStringRef) -> Option<CFType> {
    // SAFETY: valid dictionary and key; the value is borrowed, so retain it via the get rule.
    unsafe {
        let v = CFDictionaryGetValue(dict.as_concrete_TypeRef(), k as *const c_void);
        if v.is_null() { None } else { Some(CFType::wrap_under_get_rule(v)) }
    }
}

fn get_f64(dict: &CFDictionary, k: CFStringRef) -> Option<f64> {
    number_f64(&get(dict, k)?)
}

fn number_f64(v: &CFType) -> Option<f64> {
    let n = v.downcast::<CFNumber>()?.to_f64()?;
    n.is_finite().then_some(n)
}

fn get_string(dict: &CFDictionary, k: CFStringRef) -> Option<String> {
    let s = get(dict, k)?.downcast::<CFString>()?.to_string();
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!s.is_empty()).then(|| s.to_string())
}

fn get_dict(dict: &CFDictionary, k: CFStringRef) -> Option<CFDictionary> {
    get(dict, k)?.downcast::<CFDictionary>()
}

/// First number of a CFArray of numbers, or the value itself if it is a plain number.
fn get_first_f64(dict: &CFDictionary, k: CFStringRef) -> Option<f64> {
    let v = get(dict, k)?;
    if let Some(arr) = v.downcast::<CFArray>() {
        let first = *arr.get_all_values().first()?;
        if first.is_null() {
            return None;
        }
        // SAFETY: element borrowed from `arr`, which is alive; retain via get rule.
        let item = unsafe { CFType::wrap_under_get_rule(first) };
        number_f64(&item)
    } else {
        number_f64(&v)
    }
}

/// (raw width, raw height, EXIF orientation 1..=8).
fn raw_geometry(props: &CFDictionary) -> Option<(u32, u32, u32)> {
    let w = get_f64(props, unsafe { kCGImagePropertyPixelWidth })?;
    let h = get_f64(props, unsafe { kCGImagePropertyPixelHeight })?;
    if !(w >= 1.0 && h >= 1.0 && w <= u32::MAX as f64 && h <= u32::MAX as f64) {
        return None;
    }
    let o = get_f64(props, unsafe { kCGImagePropertyOrientation }).unwrap_or(1.0) as u32;
    let o = if (1..=8).contains(&o) { o } else { 1 };
    Some((w as u32, h as u32, o))
}

fn oriented(w: u32, h: u32, orientation: u32) -> (u32, u32) {
    if (5..=8).contains(&orientation) { (h, w) } else { (w, h) }
}

// ---------------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------------

/// Decode `path`. With `max_edge`, return an image whose long edge is at most that many pixels.
/// With `None`, decode at full size. Orientation is applied and colour converted to sRGB.
pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<Decoded, String> {
    decode_impl(path, max_edge, false, false)
}

/// As [`decode`], and for a file that holds more than 8-bit sRGB can (see [`holds_more`]) the
/// same pixels as extended linear sRGB light too, in `linear`. The 8-bit pixels are the ones
/// [`decode`] gives either way.
pub fn decode_wide(path: &Path, max_edge: Option<u32>) -> Result<Decoded, String> {
    decode_impl(path, max_edge, false, true)
}

/// Whether the file at `path` holds more than 8-bit sRGB can (see [`holds_more`]), going by
/// what its header says: no pixels are decoded.
pub fn is_wide(path: &Path) -> bool {
    let _pool = AutoreleasePool::new();
    let Ok(src) = open(path) else { return false };
    // SAFETY: valid source, null options; result follows the create rule (wrapped by from_ptr,
    // freed on drop). ImageIO decodes an image's pixels when they are first drawn, not here.
    let raw = unsafe { CGImageSourceCreateImageAtIndex(src.as_ptr(), src.index, std::ptr::null()) };
    if raw.is_null() {
        return false;
    }
    holds_more(&unsafe { CGImage::from_ptr(raw) })
}

/// Oriented pixel dimensions without decoding pixels.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let _pool = AutoreleasePool::new();
    let src = open(path).ok()?;
    let (w, h, o) = raw_geometry(&src.properties()?)?;
    Some(oriented(w, h, o))
}

/// What the file says about its camera and lens, for the lens profile. `None` when it names
/// neither.
pub fn shot_info(path: &Path) -> Option<crate::imaging::lens::ShotInfo> {
    let info = camera_info(path)?;
    let (make, model) = (info.camera_make.unwrap_or_default(), info.camera_model.unwrap_or_default());
    // Some cameras repeat the make in the model.
    let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) { model } else { format!("{make} {model}") };
    let shot = crate::imaging::lens::ShotInfo {
        camera: camera.trim().to_string(),
        lens: info.lens_model.unwrap_or_default().trim().to_string(),
        focal: info.focal_length.map(|f| f as f32).filter(|f| *f > 0.0),
        focal35: info.focal_length_35.map(|f| f as f32),
        aperture: info.f_number.map(|f| f as f32).filter(|f| *f > 0.0),
        distance: info.subject_distance.map(|d| d as f32),
        built_in: false,
    };
    (!shot.camera.is_empty() || !shot.lens.is_empty()).then_some(shot)
}

/// Read EXIF/TIFF capture metadata. Missing values are `None`; returns `None` only if the file
/// can't be opened as an image at all.
pub fn camera_info(path: &Path) -> Option<CameraInfo> {
    let _pool = AutoreleasePool::new();
    let src = open(path).ok()?;
    let props = src.properties()?;
    let mut info = CameraInfo::default();
    let mut offset_time = None;
    if let Some(exif) = get_dict(&props, unsafe { kCGImagePropertyExifDictionary }) {
        unsafe {
            info.iso = get_first_f64(&exif, kCGImagePropertyExifISOSpeedRatings);
            info.f_number = get_f64(&exif, kCGImagePropertyExifFNumber);
            info.exposure_time = get_f64(&exif, kCGImagePropertyExifExposureTime);
            info.focal_length = get_f64(&exif, kCGImagePropertyExifFocalLength);
            info.focal_length_35 = get_f64(&exif, kCGImagePropertyExifFocalLenIn35mmFilm).filter(|f| *f > 0.0);
            info.subject_distance = get_f64(&exif, kCGImagePropertyExifSubjectDistance).filter(|d| d.is_finite() && *d > 0.0);
            info.lens_model = get_string(&exif, kCGImagePropertyExifLensModel);
            info.date_time_original = get_string(&exif, kCGImagePropertyExifDateTimeOriginal);
            offset_time = get_string(&exif, kCGImagePropertyExifOffsetTimeOriginal);
        }
    }
    if info.lens_model.is_none() {
        // Some RAW formats only carry the lens name in the {ExifAux} dictionary.
        if let Some(aux) = get_dict(&props, unsafe { kCGImagePropertyExifAuxDictionary }) {
            info.lens_model = get_string(&aux, unsafe { kCGImagePropertyExifAuxLensModel });
        }
    }
    if let Some(tiff) = get_dict(&props, unsafe { kCGImagePropertyTIFFDictionary }) {
        unsafe {
            info.camera_make = get_string(&tiff, kCGImagePropertyTIFFMake);
            info.camera_model = get_string(&tiff, kCGImagePropertyTIFFModel);
        }
    }
    let mut gps_utc = None;
    if let Some(gps) = get_dict(&props, unsafe { kCGImagePropertyGPSDictionary }) {
        unsafe {
            let signed = |value: Option<f64>, reference: Option<String>, negative: &str| {
                value.map(|v| if reference.as_deref() == Some(negative) { -v.abs() } else { v })
            };
            let lat = signed(get_f64(&gps, kCGImagePropertyGPSLatitude), get_string(&gps, kCGImagePropertyGPSLatitudeRef), "S");
            let lon = signed(get_f64(&gps, kCGImagePropertyGPSLongitude), get_string(&gps, kCGImagePropertyGPSLongitudeRef), "W");
            info.gps = lat.zip(lon).filter(|(a, b)| a.abs() <= 90.0 && b.abs() <= 180.0 && (*a, *b) != (0.0, 0.0));
            info.gps_altitude = get_f64(&gps, kCGImagePropertyGPSAltitude)
                .map(|v| if get_f64(&gps, kCGImagePropertyGPSAltitudeRef) == Some(1.0) { -v } else { v });
            info.gps_direction = get_f64(&gps, kCGImagePropertyGPSImgDirection);
            gps_utc = get_string(&gps, kCGImagePropertyGPSDateStamp)
                .zip(get_string(&gps, kCGImagePropertyGPSTimeStamp))
                .and_then(|(date, time)| crate::capture_time::gps_utc(&date, &time));
        }
    }
    info.capture_time = info.date_time_original.as_deref().and_then(|date| {
        crate::capture_time::CaptureTime::from_exif(date, offset_time.as_deref(), gps_utc)
    });
    Some(info)
}

// ---------------------------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------------------------

/// `force_fallback` exercises the CGImageSourceCreateImageAtIndex path (used when the thumbnail
/// API returns nothing) from tests. `wide` asks for the float pixels as well, where the file
/// holds more than the 8-bit ones.
fn decode_impl(path: &Path, max_edge: Option<u32>, force_fallback: bool, wide: bool) -> Result<Decoded, String> {
    let _pool = AutoreleasePool::new();
    let name = display_name(path);
    let damaged = || format!("Couldn't read {name}: unsupported or damaged file");
    let src = open(path)?;
    let geometry = src.properties().as_ref().and_then(raw_geometry);
    let long_edge = geometry.map(|(w, h, _)| w.max(h));
    let limit = match (max_edge, long_edge) {
        (Some(m), Some(l)) => Some(m.clamp(1, l)),
        (Some(m), None) => Some(m.max(1)),
        (None, l) => l, // None: unlimited, ImageIO then renders at full size
    };

    if !force_fallback
        && let Some(image) = thumbnail(&src, limit)
    {
        let (w, h) = (image.width(), image.height());
        let rgb = render(&image, w, h).map_err(|e| format!("Couldn't read {name}: {e}"))?;
        // The same image drawn the same way, so the two line up pixel for pixel.
        let linear = if wide && holds_more(&image) { render_linear(&image, w, h).ok() } else { None };
        return Ok(Decoded { width: w as u32, height: h as u32, rgb, linear });
    }

    // Fallback: full decode, scale while drawing, then apply orientation ourselves.
    // SAFETY: valid source; result follows the create rule (wrapped by from_ptr, freed on drop).
    let raw = unsafe {
        let opts = CFDictionary::from_CFType_pairs(&[(
            key(kCGImageSourceShouldCacheImmediately),
            CFBoolean::true_value().as_CFType(),
        )]);
        CGImageSourceCreateImageAtIndex(src.as_ptr(), src.index, opts.as_concrete_TypeRef())
    };
    if raw.is_null() {
        return Err(damaged());
    }
    let image = unsafe { CGImage::from_ptr(raw) };
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 {
        return Err(damaged());
    }
    let orientation = geometry.map_or(1, |g| g.2);
    let (tw, th) = match limit {
        Some(l) if (w.max(h) as u64) > l as u64 => {
            let s = l as f64 / w.max(h) as f64;
            (((w as f64 * s).round() as usize).max(1), ((h as f64 * s).round() as usize).max(1))
        }
        _ => (w, h),
    };
    let rgb = render(&image, tw, th).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    let linear = if wide && holds_more(&image) { render_linear(&image, tw, th).ok() } else { None };
    let (rgb, ow, oh) = reorient(rgb, tw, th, orientation);
    let linear = linear.map(|light| reorient(light, tw, th, orientation).0);
    Ok(Decoded { width: ow as u32, height: oh as u32, rgb, linear })
}

/// How far outside 0..1 a channel must land for a colour to count as outside sRGB: more than
/// the rounding in a profile's numbers, less than any colour space meant to be wider.
const OUTSIDE: f64 = 0.002;

/// Whether `image` holds more than an 8-bit sRGB bitmap can: samples deeper than 8 bits (of any
/// kind: a 16-bit grey scan too), or an RGB colour space with colours outside sRGB. An untagged
/// image is sRGB to Core Graphics, and so is not wide. Grey, CMYK and palette images of 8 bits
/// are left to the 8-bit pixels.
fn holds_more(image: &CGImage) -> bool {
    if image.bits_per_component() > 8 {
        return true;
    }
    // SAFETY: a live image; its colour space is borrowed (get rule) and outlives this call.
    let space = unsafe { CGImageGetColorSpace(image.as_ptr()) };
    !space.is_null() && wider_than_srgb(space)
}

/// Whether the RGB colour space `space` has colours outside sRGB. `false` for any other kind.
fn wider_than_srgb(space: CGColorSpaceRef) -> bool {
    // SAFETY: `space` is a live colour space for the whole call. The name follows the copy
    // rule and may be null.
    unsafe {
        if CGColorSpaceGetModel(space) != MODEL_RGB {
            return false;
        }
        // Nearly every file is sRGB, which Core Graphics knows by name whatever profile said so.
        let name = CGColorSpaceCopyName(space);
        if !name.is_null() && CFString::wrap_under_create_rule(name) == key(kCGColorSpaceSRGB) {
            return false;
        }
        if CGColorSpaceIsWideGamutRGB(space) {
            return true;
        }
    }
    // Any other profile (Core Graphics calls Adobe RGB wide, but not every space that reaches
    // past sRGB somewhere): see where the corners of its cube land in sRGB's terms.
    // SAFETY: framework constant.
    let Some(srgb) = CGColorSpace::create_with_name(unsafe { kCGColorSpaceExtendedLinearSRGB }) else { return false };
    const CORNERS: [[f64; 4]; 6] = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 1.0, 1.0, 1.0],
        [1.0, 0.0, 1.0, 1.0],
        [1.0, 1.0, 0.0, 1.0],
    ];
    CORNERS.iter().any(|corner| {
        // SAFETY: `corner` has the space's three components and alpha. Both colours follow the
        // create rule and are released here; the components are read while `matched` is alive.
        unsafe {
            let colour = CGColorCreate(space, corner.as_ptr());
            if colour.is_null() {
                return false;
            }
            let matched = CGColorCreateCopyByMatchingToColorSpace(srgb.as_ptr(), INTENT_DEFAULT, colour, std::ptr::null());
            CGColorRelease(colour);
            if matched.is_null() {
                return false;
            }
            let components = CGColorGetComponents(matched);
            let outside = !components.is_null()
                && CGColorGetNumberOfComponents(matched) >= 3
                && std::slice::from_raw_parts(components, 3).iter().any(|&v| !(-OUTSIDE..=1.0 + OUTSIDE).contains(&v));
            CGColorRelease(matched);
            outside
        }
    })
}

fn thumbnail(src: &Source, limit: Option<u32>) -> Option<CGImage> {
    let t = CFBoolean::true_value().as_CFType();
    let mut pairs = unsafe {
        vec![
            (key(kCGImageSourceCreateThumbnailFromImageAlways), t.clone()),
            (key(kCGImageSourceCreateThumbnailWithTransform), t.clone()),
            (key(kCGImageSourceShouldCacheImmediately), t),
        ]
    };
    if let Some(l) = limit {
        pairs.push((
            key(unsafe { kCGImageSourceThumbnailMaxPixelSize }),
            CFNumber::from(l as i64).as_CFType(),
        ));
    }
    let opts = CFDictionary::from_CFType_pairs(&pairs);
    // SAFETY: valid source and options; result follows the create rule.
    let raw = unsafe {
        CGImageSourceCreateThumbnailAtIndex(src.as_ptr(), src.index, opts.as_concrete_TypeRef())
    };
    if raw.is_null() {
        return None;
    }
    let image = unsafe { CGImage::from_ptr(raw) };
    (image.width() > 0 && image.height() > 0).then_some(image)
}

/// Draw `image` scaled to `w`×`h` into an 8-bit premultiplied RGBA sRGB bitmap (over transparent
/// black, i.e. composited over black) and return packed RGB.
fn render(image: &CGImage, w: usize, h: usize) -> Result<Vec<u8>, String> {
    let pixels = w.checked_mul(h).filter(|_| w > 0 && h > 0).ok_or("invalid image size")?;
    let bytes = pixels
        .checked_mul(4)
        .filter(|&b| b <= isize::MAX as usize)
        .ok_or("image too large")?;
    let mut buf = vec![0u8; bytes];
    // SAFETY: framework constant.
    let space = CGColorSpace::create_with_name(unsafe { kCGColorSpaceSRGB })
        .ok_or("sRGB colour space unavailable")?;
    {
        // SAFETY: `buf` holds height*bytes_per_row bytes and outlives the context (dropped at the
        // end of this block). Result follows the create rule; from_ptr releases it.
        let ctx = unsafe {
            let p = CGBitmapContextCreate(
                buf.as_mut_ptr() as *mut c_void,
                w,
                h,
                8,
                w * 4,
                space.as_ptr(),
                kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
            );
            if p.is_null() {
                return Err("couldn't allocate bitmap".into());
            }
            CGContext::from_ptr(p)
        };
        ctx.set_interpolation_quality(CGInterpolationQuality::CGInterpolationQualityHigh);
        let rect = CGRect::new(&CGPoint::new(0.0, 0.0), &CGSize::new(w as f64, h as f64));
        ctx.draw_image(rect, image);
    }
    // RGBA -> RGB in place (destination index never overtakes the source index).
    for i in 0..pixels {
        let (s, d) = (i * 4, i * 3);
        buf[d] = buf[s];
        buf[d + 1] = buf[s + 1];
        buf[d + 2] = buf[s + 2];
    }
    buf.truncate(pixels * 3);
    buf.shrink_to_fit();
    Ok(buf)
}

/// Rows [`render_linear`] draws at a time: its scratch bitmap is this many rows of four floats
/// for each core, where the whole image in one piece would be a third more than the result.
const STRIP: usize = 128;

/// A `CGImage` several threads draw from at once.
struct Shared<'a>(&'a CGImage);

// SAFETY: a `CGImage` is immutable once made and Core Graphics lets any number of threads draw
// from one, each into a context of its own, which is all `render_linear`'s workers do with it.
unsafe impl Sync for Shared<'_> {}

impl Shared<'_> {
    fn image(&self) -> &CGImage {
        self.0
    }
}

/// Draw `image` scaled to `w`×`h` as [`render`] does, into 32-bit float bitmaps in extended
/// linear sRGB, and return packed RGB: the light of the same pixels, with nothing cut off.
/// The conversion to float is the slow part, so an image drawn at its own size (as ImageIO's
/// thumbnails are) is drawn in strips on all cores, which meet exactly. One that is scaled as
/// it is drawn (the fallback path's) is drawn in one piece: Core Graphics resamples each draw
/// on its own, and strips would show. There, too, this bitmap averages light and the 8-bit
/// one code values, so the two differ a little across a hard edge.
fn render_linear(image: &CGImage, w: usize, h: usize) -> Result<Vec<f32>, String> {
    let pixels = w.checked_mul(h).filter(|_| w > 0 && h > 0).ok_or("invalid image size")?;
    let floats = pixels
        .checked_mul(3)
        .filter(|&f| f <= isize::MAX as usize / 8)
        .ok_or("image too large")?;
    let mut out = vec![0f32; floats];
    if image.width() != w || image.height() != h {
        let mut whole = vec![0f32; pixels * 4];
        draw_strip(image, (w, h), 0, h, &mut whole)?;
        for (to, p) in out.chunks_exact_mut(3).zip(whole.chunks_exact(4)) {
            to.copy_from_slice(&opaque([p[0], p[1], p[2], p[3]]));
        }
        return Ok(out);
    }
    let shared = Shared(image);
    let failed = std::sync::atomic::AtomicBool::new(false);
    super::par_lines(&mut out, w * 3, |first, lines| {
        // The workers are new threads, with no autorelease pool of their own.
        let _pool = AutoreleasePool::new();
        let mut scratch = vec![0f32; STRIP.min(lines.len() / (w * 3)) * w * 4];
        for (i, strip) in lines.chunks_mut(STRIP * w * 3).enumerate() {
            let rows = strip.len() / (w * 3);
            let drawn = &mut scratch[..rows * w * 4];
            if draw_strip(shared.image(), (w, h), first + i * STRIP, rows, drawn).is_err() {
                failed.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            for (to, p) in strip.chunks_exact_mut(3).zip(drawn.chunks_exact(4)) {
                to.copy_from_slice(&opaque([p[0], p[1], p[2], p[3]]));
            }
        }
    });
    if failed.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("couldn't allocate bitmap".into());
    }
    Ok(out)
}

/// Rows `first .. first + rows` (from the top) of `image` drawn scaled to `size`, as
/// premultiplied RGBA floats in extended linear sRGB over transparent black, into `into`.
fn draw_strip(image: &CGImage, size: (usize, usize), first: usize, rows: usize, into: &mut [f32]) -> Result<(), String> {
    let (w, h) = size;
    debug_assert_eq!(into.len(), rows * w * 4);
    // A bitmap context draws over what its memory holds.
    into.fill(0.0);
    // SAFETY: framework constant.
    let space = CGColorSpace::create_with_name(unsafe { kCGColorSpaceExtendedLinearSRGB })
        .ok_or("linear sRGB colour space unavailable")?;
    // SAFETY: `into` holds rows*bytes_per_row bytes (16 a pixel), aligned for floats, and
    // outlives the context (dropped at the end of this function). Result follows the create
    // rule; from_ptr releases it.
    let ctx = unsafe {
        let p = CGBitmapContextCreate(
            into.as_mut_ptr() as *mut c_void,
            w,
            rows,
            32,
            w * 16,
            space.as_ptr(),
            kCGImageAlphaPremultipliedLast | FLOAT_COMPONENTS | kCGBitmapByteOrder32Host,
        );
        if p.is_null() {
            return Err("couldn't allocate bitmap".into());
        }
        CGContext::from_ptr(p)
    };
    ctx.set_interpolation_quality(CGInterpolationQuality::CGInterpolationQualityHigh);
    // Core Graphics counts rows from the bottom: the whole image is placed so that the strip's
    // rows are the ones that fall inside this context.
    let below = (h - first - rows) as f64;
    let rect = CGRect::new(&CGPoint::new(0.0, -below), &CGSize::new(w as f64, h as f64));
    ctx.draw_image(rect, image);
    Ok(())
}

/// One pixel of a premultiplied float bitmap in linear light, as three channels over black the
/// way the 8-bit bitmaps have it. Where a pixel is partly transparent, a linear bitmap holds
/// its light times its alpha and an sRGB one its code values times its alpha, which is darker;
/// the 8-bit pixels are what the rest of the app goes by, so the light is brought to agree with
/// them. Anything that isn't a number comes back as 0.
pub(super) fn opaque(p: [f32; 4]) -> [f32; 3] {
    use super::develop::{encode_srgb, srgb_to_linear};
    let alpha = p[3];
    let rgb = [p[0], p[1], p[2]];
    let rgb = if alpha > 0.0 && alpha < 1.0 {
        rgb.map(|c| {
            // The tone curve mirrored below zero, as extended sRGB has it.
            let straight = c / alpha;
            let coded = encode_srgb(straight.abs()) * alpha;
            srgb_to_linear(coded).copysign(straight)
        })
    } else {
        rgb
    };
    rgb.map(|c| if c.is_finite() { c } else { 0.0 })
}

/// Apply EXIF orientation to packed pixels of three values each. Returns (pixels, width, height).
fn reorient<T: Copy + Default>(rgb: Vec<T>, w: usize, h: usize, orientation: u32) -> (Vec<T>, usize, usize) {
    if orientation <= 1 || orientation > 8 {
        return (rgb, w, h);
    }
    let (ow, oh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![T::default(); rgb.len()];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x), // 8
            };
            let s = (sy * w + sx) * 3;
            let d = (y * ow + x) * 3;
            out[d..d + 3].copy_from_slice(&rgb[s..s + 3]);
        }
    }
    (out, ow, oh)
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::imaging::develop::encode_srgb;
    use crate::imaging::output::ColorSpace;
    use crate::imaging::space::Target;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Instant;

    /// Per-test scratch directory, removed on drop.
    pub(crate) struct TempDir(PathBuf);
    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let p = std::env::temp_dir()
                .join(format!("laika-imageio-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
        pub(crate) fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255, 255, 255];

    fn halves(w: u32, h: u32, left: [u8; 3], right: [u8; 3]) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, _| image::Rgb(if x < w / 2 { left } else { right }))
    }

    fn write_jpeg(img: &image::RgbImage, path: &Path) {
        img.save_with_format(path, image::ImageFormat::Jpeg).unwrap();
    }

    fn px(d: &Decoded, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * d.width + x) * 3) as usize;
        [d.rgb[i], d.rgb[i + 1], d.rgb[i + 2]]
    }

    fn assert_near(got: [u8; 3], want: [u8; 3], tol: i32, what: &str) {
        let ok = got.iter().zip(want).all(|(&g, w)| (g as i32 - w as i32).abs() <= tol);
        assert!(ok, "{what}: got {got:?}, want {want:?} ±{tol}");
    }

    /// Check a left/right split image at the centres of each half.
    fn check_halves(d: &Decoded, left: [u8; 3], right: [u8; 3], tol: i32, what: &str) {
        assert_eq!(d.rgb.len(), (d.width * d.height * 3) as usize, "{what}: buffer size");
        let y = d.height / 2;
        assert_near(px(d, d.width / 4, y), left, tol, &format!("{what} left"));
        assert_near(px(d, d.width * 3 / 4, y), right, tol, &format!("{what} right"));
    }

    pub(crate) fn sips(args: &[&str]) -> bool {
        match Command::new("/usr/bin/sips").args(args).output() {
            Ok(o) if o.status.success() => true,
            Ok(o) => {
                println!("note: sips {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
                false
            }
            Err(e) => {
                println!("note: couldn't run sips: {e}");
                false
            }
        }
    }

    pub(crate) const PROFILES: &str = "/System/Library/ColorSync/Profiles";

    /// `from` again at `to` (in the format `to`'s extension names) with the ColorSync profile
    /// `profile` attached to its pixels as they are: the numbers in the file don't change, what
    /// they mean does. `false` when `sips` can't.
    pub(crate) fn tagged(from: &Path, profile: &str, to: &Path) -> bool {
        let format = match to.extension().and_then(|e| e.to_str()) {
            Some("tiff") => "tiff",
            Some("heic") => "heic",
            Some("jpg") => "jpeg",
            _ => "png",
        };
        let profile = format!("{PROFILES}/{profile}");
        sips(&["--embedProfile", &profile, "-s", "format", format, from.to_str().unwrap(), "--out", to.to_str().unwrap()])
    }

    /// A PNG of two flat halves whose numbers are to be read in `profile`'s space.
    pub(crate) fn tagged_halves(dir: &TempDir, name: &str, profile: &str, left: [u8; 3], right: [u8; 3]) -> Option<PathBuf> {
        let (plain, out) = (dir.path(&format!("plain-{name}")), dir.path(name));
        halves(64, 48, left, right).save(&plain).unwrap();
        tagged(&plain, profile, &out).then_some(out)
    }

    /// The float pixel at `x`, `y`.
    fn light(d: &Decoded, x: u32, y: u32) -> [f32; 3] {
        let i = ((y * d.width + x) * 3) as usize;
        let linear = d.linear.as_ref().expect("float pixels");
        [linear[i], linear[i + 1], linear[i + 2]]
    }

    /// 0..1 as 8-bit levels.
    fn levels(v: [f32; 3]) -> [u8; 3] {
        v.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }

    /// The most, in 8-bit levels, by which the float pixels of `d` differ from its 8-bit ones,
    /// over the pixels sRGB can hold (the others are cut off in the 8-bit ones).
    fn worst_gap(d: &Decoded) -> f32 {
        let linear = d.linear.as_ref().expect("float pixels");
        assert_eq!(linear.len(), d.rgb.len(), "three floats for every three bytes");
        let mut worst = 0f32;
        for (light, bytes) in linear.chunks_exact(3).zip(d.rgb.chunks_exact(3)) {
            if light.iter().all(|v| (0.0..=1.0).contains(v)) {
                for c in 0..3 {
                    worst = worst.max((encode_srgb(light[c]) * 255.0 - bytes[c] as f32).abs());
                }
            }
        }
        worst
    }

    /// Insert an EXIF APP1 segment carrying only an Orientation tag right after SOI.
    fn with_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(b"MM\0\x2a\0\0\0\x08"); // big-endian TIFF header, IFD0 at 8
        payload.extend_from_slice(&[0, 1]); // one entry
        payload.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]); // Orientation, SHORT, count 1
        payload.extend_from_slice(&orientation.to_be_bytes());
        payload.extend_from_slice(&[0, 0]); // value padding
        payload.extend_from_slice(&[0, 0, 0, 0]); // no next IFD
        let len = (payload.len() + 2) as u16;
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn jpeg_full_and_scaled() {
        let dir = TempDir::new("jpeg");
        let p = dir.path("halves.jpg");
        write_jpeg(&halves(600, 400, RED, BLUE), &p);

        assert_eq!(dimensions(&p), Some((600, 400)));
        let full = decode(&p, None).unwrap();
        assert_eq!((full.width, full.height), (600, 400));
        check_halves(&full, RED, BLUE, 6, "jpeg full");

        let small = decode(&p, Some(150)).unwrap();
        assert_eq!((small.width, small.height), (150, 100));
        check_halves(&small, RED, BLUE, 6, "jpeg 150");

        // Never upscales.
        let big = decode(&p, Some(5000)).unwrap();
        assert_eq!((big.width, big.height), (600, 400));

        // Fallback path agrees.
        let fb = decode_impl(&p, Some(150), true, false).unwrap();
        assert_eq!((fb.width, fb.height), (150, 100));
        check_halves(&fb, RED, BLUE, 6, "jpeg 150 fallback");
    }

    #[test]
    fn png_decodes() {
        let dir = TempDir::new("png");
        let p = dir.path("halves.png");
        halves(64, 32, GREEN, WHITE).save(&p).unwrap();
        let d = decode(&p, None).unwrap();
        assert_eq!((d.width, d.height), (64, 32));
        check_halves(&d, GREEN, WHITE, 2, "png");
    }

    #[test]
    fn heic_via_sips() {
        let dir = TempDir::new("heic");
        let jpg = dir.path("in.jpg");
        let heic = dir.path("out.heic");
        write_jpeg(&halves(600, 400, RED, BLUE), &jpg);
        if !sips(&["-s", "format", "heic", jpg.to_str().unwrap(), "--out", heic.to_str().unwrap()])
        {
            println!("note: skipping HEIC test (sips couldn't produce HEIC)");
            return;
        }
        assert_eq!(dimensions(&heic), Some((600, 400)));
        let full = decode(&heic, None).unwrap();
        assert_eq!((full.width, full.height), (600, 400));
        check_halves(&full, RED, BLUE, 8, "heic full");
        let small = decode(&heic, Some(150)).unwrap();
        assert_eq!((small.width, small.height), (150, 100));
        check_halves(&small, RED, BLUE, 8, "heic 150");
    }

    /// A Display P3 HEIC must be converted into sRGB, not passed through raw.
    #[test]
    fn display_p3_heic_is_converted() {
        let dir = TempDir::new("p3");
        let jpg = dir.path("srgb.jpg");
        let p3 = dir.path("p3.jpg");
        let heic = dir.path("p3.heic");
        write_jpeg(&halves(600, 400, RED, GREEN), &jpg);
        let profile = "/System/Library/ColorSync/Profiles/Display P3.icc";
        if !sips(&["-m", profile, jpg.to_str().unwrap(), "--out", p3.to_str().unwrap()])
            || !sips(&["-s", "format", "heic", p3.to_str().unwrap(), "--out", heic.to_str().unwrap()])
        {
            println!("note: skipping P3 test (sips couldn't produce a P3 HEIC)");
            return;
        }
        // Sanity: the fixture's raw (unmanaged) values really are P3-encoded, i.e. far from sRGB.
        let raw = image::open(&p3).unwrap().to_rgb8();
        let raw_green = raw.get_pixel(450, 200).0;
        println!("raw P3-encoded green = {raw_green:?}");
        assert!(raw_green[0] > 60, "fixture doesn't look P3-encoded: {raw_green:?}");

        for (path, what) in [(&p3, "p3 jpeg"), (&heic, "p3 heic")] {
            let d = decode(path, None).unwrap();
            println!("{what}: left {:?} right {:?}", px(&d, 150, 200), px(&d, 450, 200));
            check_halves(&d, RED, GREEN, 10, what);
        }
    }

    /// Display P3's own red is outside sRGB: the 8-bit pixels can only say sRGB's red, the
    /// float ones keep it, as linear sRGB with channels out of range.
    #[test]
    fn display_p3_red_keeps_its_colour() {
        let dir = TempDir::new("p3-red");
        let Some(png) = tagged_halves(&dir, "p3.png", "Display P3.icc", RED, GREEN) else {
            println!("note: skipping (sips couldn't tag a PNG as Display P3)");
            return;
        };
        let wide = decode_wide(&png, None).unwrap();
        let red = light(&wide, 16, 24);
        println!("P3 red as linear sRGB: {red:?}; P3 green: {:?}", light(&wide, 48, 24));
        for (got, want) in red.iter().zip([1.2249, -0.0421, -0.0197]) {
            assert!((got - want).abs() < 0.002, "P3 red is {red:?}");
        }
        let p3 = Target::of(ColorSpace::DisplayP3);
        assert_near(levels(p3.encode_linear(red)), RED, 1, "back in Display P3");
        assert_near(levels(p3.encode_linear(light(&wide, 48, 24))), GREEN, 1, "green back in Display P3");
        // The 8-bit pixels are the ones a plain decode gives, as they always were: sRGB's red.
        let plain = decode(&png, None).unwrap();
        assert!(plain.linear.is_none());
        assert_eq!(wide.rgb, plain.rgb);
        assert_eq!((px(&wide, 16, 24), px(&wide, 48, 24)), (RED, GREEN));
        // Scaled down, the float pixels are still there and still that colour.
        let small = decode_wide(&png, Some(32)).unwrap();
        assert_eq!((small.width, small.height), (32, 24));
        assert_eq!(small.linear.as_ref().unwrap().len(), 32 * 24 * 3);
        assert!((light(&small, 8, 12)[0] - 1.2249).abs() < 0.002);
        // The fallback path draws the same.
        let fallback = decode_impl(&png, None, true, true).unwrap();
        assert!((light(&fallback, 16, 24)[0] - 1.2249).abs() < 0.002 && fallback.rgb == plain.rgb);

        // A HEIC as a phone writes them: lossy, so only nearly the corner.
        let heic = dir.path("p3.heic");
        if sips(&["-s", "format", "heic", png.to_str().unwrap(), "--out", heic.to_str().unwrap()]) {
            let d = decode_wide(&heic, None).unwrap();
            let red = light(&d, 16, 24);
            println!("P3 HEIC red: {red:?}");
            assert!(red[0] > 1.15 && red[1] < -0.02 && red[2] < 0.0, "{red:?}");
            assert_eq!(d.rgb, decode(&heic, None).unwrap().rgb);
        }
    }

    /// Adobe RGB's green is far outside sRGB: its red channel there is well below zero.
    #[test]
    fn adobe_rgb_green_has_negative_red() {
        let dir = TempDir::new("adobe");
        let Some(png) = tagged_halves(&dir, "adobe.png", "AdobeRGB1998.icc", RED, GREEN) else {
            println!("note: skipping (sips couldn't tag a PNG as Adobe RGB)");
            return;
        };
        let d = decode_wide(&png, None).unwrap();
        let green = light(&d, 48, 24);
        println!("Adobe RGB green as linear sRGB: {green:?}; red: {:?}", light(&d, 16, 24));
        assert!(green[0] < -0.3 && green[1] > 0.99 && green[2] < 0.0, "{green:?}");
        assert_near(levels(Target::of(ColorSpace::AdobeRgb).encode_linear(green)), GREEN, 1, "back in Adobe RGB");
        assert_eq!(px(&d, 48, 24), GREEN, "the 8-bit pixels stop at sRGB's green");
        assert_eq!(d.rgb, decode(&png, None).unwrap().rgb);
    }

    /// A 16-bit ProPhoto TIFF holds colours no display has: they come through, with all the
    /// levels between.
    #[test]
    fn prophoto_16_bit_tiff_keeps_colour_outside_display_p3() {
        let dir = TempDir::new("prophoto");
        let (png, tiff) = (dir.path("deep.png"), dir.path("prophoto.tiff"));
        // Green at full strength on the left; a ramp of 1024 greys on the right.
        let deep = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(2048, 8, |x, _| {
            if x < 1024 { image::Rgb([0, 65535, 0]) } else { image::Rgb([(x - 1024) as u16 * 64; 3]) }
        });
        deep.save(&png).unwrap();
        if !tagged(&png, "ROMM RGB.icc", &tiff) {
            println!("note: skipping (sips couldn't write a ProPhoto TIFF)");
            return;
        }
        let d = decode_wide(&tiff, None).unwrap();
        let green = light(&d, 512, 4);
        // In Display P3's own terms the colour is still out of range: outside Display P3 too.
        let to_p3 = *Target::of(ColorSpace::DisplayP3).matrix().expect("Display P3");
        let in_p3 = to_p3.map(|row| row[0] * green[0] + row[1] * green[1] + row[2] * green[2]);
        println!("ProPhoto green as linear sRGB: {green:?}, as linear Display P3: {in_p3:?}");
        assert!(green[0] < -0.6 && green[1] > 1.15, "{green:?}");
        assert!(in_p3[0] < -0.2 && in_p3[1] > 1.05, "outside Display P3: {in_p3:?}");
        assert_near(levels(Target::of(ColorSpace::ProPhoto).encode_linear(green)), GREEN, 1, "back in ProPhoto");
        // Greys are grey whatever the space, and the ramp keeps far more than 256 steps.
        let mut steps: Vec<u32> = (1024..2048).map(|x| light(&d, x, 4)).map(|p| p[1].to_bits()).collect();
        steps.dedup();
        println!("the ramp of 1024 greys has {} different values", steps.len());
        assert!(steps.len() > 900, "{} steps", steps.len());
        let grey = light(&d, 1536, 4);
        assert!((grey[0] - grey[1]).abs() < 2e-3 && (grey[2] - grey[1]).abs() < 2e-3, "{grey:?}");
        assert_eq!(d.rgb, decode(&tiff, None).unwrap().rgb);
    }

    /// What 8-bit sRGB holds whole is left to it: no float pixels, and nothing else changes.
    #[test]
    fn eight_bit_srgb_has_no_float_pixels() {
        let dir = TempDir::new("plain-srgb");
        let jpg = dir.path("plain.jpg");
        write_jpeg(&halves(600, 400, RED, BLUE), &jpg);
        let d = decode_wide(&jpg, None).unwrap();
        assert!(d.linear.is_none(), "an untagged JPEG is sRGB");
        assert_eq!(d.rgb, decode(&jpg, None).unwrap().rgb);
        assert!(!is_wide(&jpg));
        // Tagged as sRGB (sips attaches the profile when it converts): still nothing more to keep.
        let tagged_jpg = dir.path("tagged.jpg");
        if tagged(&jpg, "sRGB Profile.icc", &tagged_jpg) {
            assert!(decode_wide(&tagged_jpg, None).unwrap().linear.is_none(), "an sRGB profile");
            assert!(decode_impl(&tagged_jpg, None, true, true).unwrap().linear.is_none(), "an sRGB profile, fallback");
            assert!(!is_wide(&tagged_jpg));
        }
        let png = dir.path("plain.png");
        halves(64, 32, GREEN, WHITE).save(&png).unwrap();
        assert!(decode_wide(&png, None).unwrap().linear.is_none(), "an untagged PNG is sRGB");
        // Grey, a palette and CMYK in 8 bits stay 8-bit.
        let grey = dir.path("grey.png");
        image::GrayImage::from_fn(64, 32, |x, _| image::Luma([(x * 4) as u8])).save(&grey).unwrap();
        assert!(decode_wide(&grey, None).unwrap().linear.is_none(), "8-bit grey");
        assert!(!is_wide(&grey));
        let cmyk = dir.path("cmyk.tiff");
        let profile = format!("{PROFILES}/Generic CMYK Profile.icc");
        if sips(&["-m", &profile, "-s", "format", "tiff", png.to_str().unwrap(), "--out", cmyk.to_str().unwrap()]) {
            assert!(decode_wide(&cmyk, None).unwrap().linear.is_none(), "8-bit CMYK");
            assert!(!is_wide(&cmyk));
        }
    }

    /// Sixteen bits of plain sRGB: the float pixels say what the 8-bit ones say, to within the
    /// half level those are rounded by, and tell apart levels the 8-bit ones can't.
    #[test]
    fn sixteen_bit_srgb_is_finer_than_its_8_bit_view() {
        let dir = TempDir::new("deep-srgb");
        let (png, tiff) = (dir.path("deep.png"), dir.path("deep.tiff"));
        // 1024 levels a channel, where 8 bits have 256.
        let deep = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(1024, 8, |x, _| {
            image::Rgb([x as u16 * 64, 65535 - x as u16 * 64, 20000 + x as u16 * 16])
        });
        deep.save(&png).unwrap();
        let mut files = vec![(png.clone(), "untagged 16-bit PNG")];
        // sips writes a TIFF with the sRGB profile attached.
        if sips(&["-s", "format", "tiff", png.to_str().unwrap(), "--out", tiff.to_str().unwrap()]) {
            files.push((tiff, "16-bit sRGB TIFF"));
        }
        for (path, what) in files {
            assert!(is_wide(&path), "{what}");
            let d = decode_wide(&path, None).unwrap();
            assert_eq!((d.width, d.height), (1024, 8), "{what}");
            assert_eq!(d.rgb, decode(&path, None).unwrap().rgb, "{what}");
            let worst = worst_gap(&d);
            let linear = d.linear.as_ref().unwrap();
            assert!(linear.iter().all(|v| (0.0..=1.0).contains(v)), "{what}: plain sRGB has nothing out of range");
            let mut reds: Vec<u32> = linear.chunks_exact(3).take(1024).map(|p| p[0].to_bits()).collect();
            reds.dedup();
            let mut bytes: Vec<u8> = d.rgb.chunks_exact(3).take(1024).map(|p| p[0]).collect();
            bytes.dedup();
            println!("{what}: float and 8-bit pixels differ by at most {worst:.3} levels; {} values of red against {}", reds.len(), bytes.len());
            assert!(worst <= 0.51, "{what}: {worst} levels apart");
            assert!(bytes.len() <= 256 && reds.len() > 900, "{what}: {} values", reds.len());
            // And they are the file's own numbers: level x * 64 of 65535.
            for x in [0usize, 1, 100, 517, 1023] {
                let want = crate::imaging::develop::srgb_to_linear(x as f32 * 64.0 / 65535.0);
                assert!((linear[x * 3] - want).abs() < 2e-4 + want * 2e-3, "{what} at {x}: {} for {want}", linear[x * 3]);
            }
        }
        // A 16-bit grey scan is deep too.
        let grey = dir.path("grey16.png");
        image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_fn(64, 8, |x, _| image::Luma([x as u16 * 1000])).save(&grey).unwrap();
        let d = decode_wide(&grey, None).unwrap();
        assert!(worst_gap(&d) <= 0.51, "16-bit grey: {}", worst_gap(&d));
    }

    /// A profile that is neither sRGB nor one Core Graphics calls wide still counts when it
    /// reaches outside sRGB: Apple's Generic RGB does, a little.
    #[test]
    fn any_rgb_profile_reaching_past_srgb_counts_as_wide() {
        let dir = TempDir::new("generic");
        let Some(png) = tagged_halves(&dir, "generic.png", "Generic RGB Profile.icc", RED, GREEN) else { return };
        let d = decode_wide(&png, None).unwrap();
        let (red, green) = (light(&d, 16, 24), light(&d, 48, 24));
        println!("Generic RGB red {red:?}, green {green:?}");
        assert!(red[0] > 1.01 && green[0] < -0.01, "{red:?} {green:?}");
        assert!(is_wide(&png));
    }

    /// Partly transparent pixels are composited over black: the float pixels must come to the
    /// same thing as the 8-bit ones, which scale code values (not light) by the alpha.
    #[test]
    fn transparency_agrees_with_the_8_bit_view() {
        let dir = TempDir::new("alpha");
        let png = dir.path("alpha16.png");
        image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(64, 48, |x, _| {
            image::Rgba([40000, 20000, 10000, if x < 32 { 32768 } else { 65535 }])
        })
        .save(&png)
        .unwrap();
        let d = decode_wide(&png, None).unwrap();
        println!("half transparent: {:?} as light, {:?} in 8 bits; opaque {:?}, {:?}", light(&d, 16, 24), px(&d, 16, 24), light(&d, 48, 24), px(&d, 48, 24));
        assert!(worst_gap(&d) <= 0.6, "{} levels apart", worst_gap(&d));
        assert_near(px(&d, 16, 24), [78, 39, 19], 1, "half of the code values");
        // Not a number, and nothing at all, come back as black.
        assert_eq!(opaque([f32::NAN, f32::INFINITY, -0.25, 1.0]), [0.0, 0.0, -0.25]);
        assert_eq!(opaque([0.0, 0.0, 0.0, 0.0]), [0.0; 3]);
        assert_eq!(opaque([1.5, -0.1, 0.25, 1.0]), [1.5, -0.1, 0.25]);
    }

    /// The float pixels of an image drawn at its own size are drawn in strips, on several
    /// threads once there are enough of them: the strips meet exactly, as if the image had been
    /// drawn in one piece. (Scaled, they would not, which is why a scaled draw is one piece.)
    #[test]
    fn strips_meet_without_a_seam() {
        let dir = TempDir::new("strips");
        let p = dir.path("noise.jpg");
        // Something different in every pixel, so a strip a row out of place would show.
        let img = image::RgbImage::from_fn(700, 900, |x, y| {
            let v = |k: u32| (crate::imaging::noise::hash(x + k * 977, y) * 255.0) as u8;
            image::Rgb([v(0), v(1), v(2)])
        });
        write_jpeg(&img, &p);
        let _pool = AutoreleasePool::new();
        let image = thumbnail(&open(&p).unwrap(), None).expect("the image");
        // At its own size: seven strips and more, on several threads. Then scaled.
        for (w, h) in [(700, 900), (311, 400)] {
            let strips = render_linear(&image, w, h).unwrap();
            let mut whole = vec![0f32; w * h * 4];
            draw_strip(&image, (w, h), 0, h, &mut whole).unwrap();
            let worst = strips
                .chunks_exact(3)
                .zip(whole.chunks_exact(4))
                .flat_map(|(a, b)| [0, 1, 2].map(|c| (a[c] - b[c]).abs()))
                .fold(0f32, f32::max);
            println!("{w}×{h}: as drawn and in one piece differ by at most {worst}");
            assert_eq!(worst, 0.0, "{w}×{h}");
        }
    }

    /// A rotated wide file: the float pixels are turned exactly as the 8-bit ones are, by
    /// ImageIO's transform and by ours, whole and scaled down.
    #[test]
    fn oriented_wide_file_lines_up_with_its_8_bit_view() {
        let dir = TempDir::new("orient-wide");
        let (plain, p3) = (dir.path("plain.jpg"), dir.path("p3.jpg"));
        // Colours inside sRGB, so the two views can be compared everywhere, and a different
        // one in each corner, so a wrong turn shows.
        let img = image::RgbImage::from_fn(300, 200, |x, y| {
            image::Rgb(match (x < 150, y < 100) {
                (true, true) => [200, 70, 60],
                (false, true) => [70, 170, 80],
                (true, false) => [60, 80, 190],
                (false, false) => [225, 225, 225],
            })
        });
        write_jpeg(&img, &plain);
        let profile = format!("{PROFILES}/Display P3.icc");
        if !sips(&["-m", &profile, plain.to_str().unwrap(), "--out", p3.to_str().unwrap()]) {
            println!("note: skipping (sips couldn't produce a P3 JPEG)");
            return;
        }
        let bytes = std::fs::read(&p3).unwrap();
        for o in 1..=8u16 {
            let p = dir.path(&format!("o{o}.jpg"));
            std::fs::write(&p, with_orientation(&bytes, o)).unwrap();
            let want = if o >= 5 { (200, 300) } else { (300, 200) };
            let small = if o >= 5 { (100, 150) } else { (150, 100) };
            for (d, size, what) in [
                (decode_wide(&p, None).unwrap(), want, "whole"),
                (decode_impl(&p, None, true, true).unwrap(), want, "whole, fallback"),
                (decode_wide(&p, Some(150)).unwrap(), small, "small"),
                (decode_impl(&p, Some(150), true, true).unwrap(), small, "small, fallback"),
            ] {
                assert_eq!((d.width, d.height), size, "orientation {o} {what}");
                // Scaled while drawing (the fallback alone does that), the two bitmaps average
                // across an edge differently, one in light and one in code values: there the
                // middles of the four corners are compared, elsewhere every pixel.
                let worst = if what == "small, fallback" {
                    let mut worst = 0f32;
                    for (fx, fy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                        let (x, y) = (d.width * fx / 4, d.height * fy / 4);
                        let (float, eight) = (light(&d, x, y), px(&d, x, y));
                        for c in 0..3 {
                            worst = worst.max((encode_srgb(float[c]) * 255.0 - eight[c] as f32).abs());
                        }
                    }
                    worst
                } else {
                    worst_gap(&d)
                };
                assert!(worst <= 1.0, "orientation {o} {what}: float and 8-bit pixels are {worst} levels apart");
                // And the corners are where the turn puts them: the 8-bit pixels of a plain
                // decode, which the tests above hold to ImageIO's.
                assert_eq!(d.rgb, decode_impl(&p, if what.starts_with("small") { Some(150) } else { None }, what.ends_with("fallback"), false).unwrap().rgb);
            }
        }
        // The stored top left (red) is the top right once turned a quarter clockwise.
        let turned = decode_wide(&dir.path("o6.jpg"), None).unwrap();
        let corner = light(&turned, 150, 50);
        assert!(corner[0] > 0.4 && corner[0] > 3.0 * corner[1], "{corner:?}");
    }

    #[test]
    fn exif_orientation_6_swaps_dimensions() {
        let dir = TempDir::new("orient6");
        let plain = dir.path("plain.jpg");
        let rotated = dir.path("rot6.jpg");
        write_jpeg(&halves(600, 400, RED, BLUE), &plain);
        std::fs::write(&rotated, with_orientation(&std::fs::read(&plain).unwrap(), 6)).unwrap();

        assert_eq!(dimensions(&rotated), Some((400, 600)));
        for (d, what) in [
            (decode(&rotated, None).unwrap(), "full"),
            (decode_impl(&rotated, None, true, false).unwrap(), "fallback full"),
        ] {
            assert_eq!((d.width, d.height), (400, 600), "{what}");
            // Orientation 6 = rotate 90° CW for display: stored left (red) becomes the top.
            assert_near(px(&d, 200, 150), RED, 6, &format!("{what} top"));
            assert_near(px(&d, 200, 450), BLUE, 6, &format!("{what} bottom"));
        }
        let small = decode(&rotated, Some(150)).unwrap();
        assert_eq!((small.width, small.height), (100, 150));
        assert_near(px(&small, 50, 35), RED, 6, "small top");
        assert_near(px(&small, 50, 115), BLUE, 6, "small bottom");
    }

    /// All 8 orientations: ImageIO's transform (thumbnail path) and our `reorient` (fallback path)
    /// must agree on an asymmetric quadrant pattern.
    #[test]
    fn all_orientations_match_fallback() {
        let dir = TempDir::new("orient-all");
        let plain = dir.path("plain.jpg");
        let img = image::RgbImage::from_fn(300, 200, |x, y| {
            image::Rgb(match (x < 150, y < 100) {
                (true, true) => RED,
                (false, true) => GREEN,
                (true, false) => BLUE,
                (false, false) => WHITE,
            })
        });
        write_jpeg(&img, &plain);
        let bytes = std::fs::read(&plain).unwrap();
        for o in 1..=8u16 {
            let p = dir.path(&format!("o{o}.jpg"));
            std::fs::write(&p, with_orientation(&bytes, o)).unwrap();
            let want = if o >= 5 { (200, 300) } else { (300, 200) };
            assert_eq!(dimensions(&p), Some(want), "orientation {o}");
            let a = decode(&p, None).unwrap();
            let b = decode_impl(&p, None, true, false).unwrap();
            assert_eq!((a.width, a.height), want, "orientation {o}");
            assert_eq!((b.width, b.height), want, "orientation {o} fallback");
            for (fx, fy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let (x, y) = (a.width * fx / 4, a.height * fy / 4);
                assert_near(px(&b, x, y), px(&a, x, y), 6, &format!("orientation {o} at {x},{y}"));
            }
        }
    }

    #[test]
    fn camera_info_without_exif() {
        let dir = TempDir::new("noexif");
        let p = dir.path("plain.jpg");
        write_jpeg(&halves(60, 40, RED, BLUE), &p);
        let info = camera_info(&p);
        println!("camera_info(no exif) = {info:?}");
        assert!(info.is_none() || info == Some(CameraInfo::default()), "{info:?}");
    }

    #[test]
    fn missing_and_non_image_files_error() {
        let dir = TempDir::new("errors");
        let missing = dir.path("IMG_0001.HEIC");
        let e = decode(&missing, None).err().unwrap();
        assert_eq!(e, "Couldn't read IMG_0001.HEIC: file not found");
        assert_eq!(dimensions(&missing), None);
        assert_eq!(camera_info(&missing), None);

        let text = dir.path("notes.jpg");
        std::fs::write(&text, b"definitely not a picture\n").unwrap();
        let e = decode(&text, Some(100)).err().unwrap();
        assert_eq!(e, "Couldn't read notes.jpg: unsupported or damaged file");
        assert_eq!(dimensions(&text), None);
        assert_eq!(camera_info(&text), None);

        let empty = dir.path("empty.heic");
        std::fs::write(&empty, b"").unwrap();
        assert!(decode(&empty, None).is_err());

        // Truncated JPEG: header present, no scan data.
        let good = dir.path("good.jpg");
        write_jpeg(&halves(600, 400, RED, BLUE), &good);
        let bytes = std::fs::read(&good).unwrap();
        let trunc = dir.path("trunc.jpg");
        std::fs::write(&trunc, &bytes[..200]).unwrap();
        let r = decode(&trunc, None);
        println!("truncated jpeg -> {:?}", r.as_ref().map(|d| (d.width, d.height)));

        assert!(decode(&dir.0, None).is_err());
    }

    #[test]
    fn concurrent_decodes() {
        let dir = TempDir::new("threads");
        let p = dir.path("halves.jpg");
        write_jpeg(&halves(1200, 800, RED, BLUE), &p);
        let heic = dir.path("halves.heic");
        let have_heic =
            sips(&["-s", "format", "heic", p.to_str().unwrap(), "--out", heic.to_str().unwrap()]);
        std::thread::scope(|s| {
            for i in 0..8 {
                let path = if have_heic && i % 2 == 1 { &heic } else { &p };
                s.spawn(move || {
                    for _ in 0..10 {
                        let d = decode(path, Some(300)).unwrap();
                        assert_eq!((d.width, d.height), (300, 200));
                        check_halves(&d, RED, BLUE, 8, "threaded");
                        assert_eq!(dimensions(path), Some((1200, 800)));
                        assert!(camera_info(path).is_some());
                    }
                });
            }
        });
    }

    /// What a 12 MP Display P3 photo costs to decode, whole and at the develop preview's size:
    /// `cargo test timing_12mp_display_p3 -- --nocapture`.
    #[test]
    fn timing_12mp_display_p3() {
        let dir = TempDir::new("timing-p3");
        let (srgb, jpg, heic) = (dir.path("srgb.jpg"), dir.path("p3.jpg"), dir.path("p3.heic"));
        let img = image::RgbImage::from_fn(4000, 3000, |x, y| {
            let soft = crate::imaging::noise::fbm(x as f32 / 400.0, y as f32 / 300.0);
            let fine = crate::imaging::noise::hash(x, y) * 0.06;
            image::Rgb([0.9 * soft + fine, 0.3 + 0.5 * soft, 0.8 - 0.6 * soft + fine].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8))
        });
        write_jpeg(&img, &srgb);
        let profile = "/System/Library/ColorSync/Profiles/Display P3.icc";
        if !sips(&["-m", profile, srgb.to_str().unwrap(), "--out", jpg.to_str().unwrap()]) {
            println!("note: skipping the P3 timing (sips couldn't produce a P3 JPEG)");
            return;
        }
        let have_heic = sips(&["-s", "format", "heic", jpg.to_str().unwrap(), "--out", heic.to_str().unwrap()]);
        for (path, what) in [(&jpg, "JPEG"), (&heic, "HEIC")] {
            if what == "HEIC" && !have_heic {
                continue;
            }
            // The quickest of a few: other work on the machine only ever adds time.
            for edge in [None, Some(1800)] {
                let mut best = [std::time::Duration::MAX; 3];
                let mut timed = |slot: usize, t: Instant| best[slot] = best[slot].min(t.elapsed());
                for _ in 0..3 {
                    let t = Instant::now();
                    let eight = decode(path, edge).unwrap();
                    timed(0, t);
                    let t = Instant::now();
                    let wide = decode_wide(path, edge).unwrap();
                    timed(1, t);
                    let t = Instant::now();
                    let source = crate::imaging::decode::decode_file(path, edge).unwrap();
                    timed(2, t);
                    assert_eq!((eight.width, eight.height), (source.width, source.height));
                    assert!(wide.linear.is_some() && source.linear.is_some() && source.as_shot.is_none());
                    assert_eq!(wide.rgb, eight.rgb);
                    // Drawn in strips on several threads, the float pixels are still the 8-bit
                    // ones' light everywhere (HEIC's are P3 colours a little outside sRGB here
                    // and there, which are not compared).
                    let gap = worst_gap(&wide);
                    assert!(gap <= 1.0, "{what} at {edge:?}: float and 8-bit pixels are {gap} levels apart");
                }
                println!(
                    "timing: 12 MP P3 {what} max_edge={edge:?}: 8-bit pixels alone {:?}, with float pixels {:?}, decode_file {:?}",
                    best[0], best[1], best[2]
                );
            }
        }
    }

    #[test]
    fn timing_4000x3000_jpeg() {
        let dir = TempDir::new("timing");
        let p = dir.path("big.jpg");
        let img = image::RgbImage::from_fn(4000, 3000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8])
        });
        write_jpeg(&img, &p);
        for run in 1..=2 {
            let t = Instant::now();
            let d = decode(&p, Some(360)).unwrap();
            let t_small = t.elapsed();
            assert_eq!((d.width, d.height), (360, 270));
            let t = Instant::now();
            let d = decode(&p, None).unwrap();
            let t_full = t.elapsed();
            assert_eq!((d.width, d.height), (4000, 3000));
            // Asked for float pixels too, a plain sRGB JPEG has none and costs no more.
            let t = Instant::now();
            let wide = decode_wide(&p, None).unwrap();
            println!("timing run {run}: 4000x3000 sRGB JPEG full, float pixels asked for: {:?}", t.elapsed());
            assert!(wide.linear.is_none() && wide.rgb == d.rgb);
            let t = Instant::now();
            let dims = dimensions(&p);
            let t_dims = t.elapsed();
            assert_eq!(dims, Some((4000, 3000)));
            println!(
                "timing run {run}: 4000x3000 JPEG max_edge=360: {t_small:?}, full: {t_full:?}, dimensions: {t_dims:?}"
            );
        }
    }
}

