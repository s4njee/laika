//! Linux HEIC/HEIF through the installed libheif and its HEVC codecs.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use image::{DynamicImage, ImageBuffer};

type Handle = *mut c_void;
type Release = unsafe extern "C" fn(Handle);

const MAX_PIXELS: u64 = 120_000_000;
const COMPRESSION_HEVC: c_int = 1;
const COLORSPACE_RGB: c_int = 1;
const CHROMA_RGB8: c_int = 10;
const CHROMA_RGB16_LE: c_int = 14;
const CHANNEL_INTERLEAVED: c_int = 10;

pub(crate) const NEEDS_CODEC: &str = "HEIC/HEIF needs a system libheif HEVC decoder. Install it through your distribution or convert the photo to JPEG or TIFF.";

#[derive(Debug)]
pub(crate) enum Error {
    Unavailable,
    Invalid(String),
}

#[repr(C)]
struct Status {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

impl Status {
    fn check(self) -> Result<(), Error> {
        if self.code == 0 {
            return Ok(());
        }
        if self.code == 4 && self.subcode == 3000 {
            return Err(Error::Unavailable);
        }
        let reason = if self.message.is_null() {
            "Invalid HEIF image".into()
        } else {
            // SAFETY: libheif returns a NUL-terminated error message.
            unsafe { CStr::from_ptr(self.message) }.to_string_lossy().into_owned()
        };
        Err(Error::Invalid(reason))
    }
}

// We only read the version-1 prefix of the allocated NCLX profile.
#[repr(C)]
struct Nclx {
    version: u8,
    primaries: c_int,
    transfer: c_int,
}

macro_rules! libheif_api {
    ($table:ident { $( $name:ident($($arg:ty),*) $(-> $ret:ty)?; )* }) => {
        #[allow(non_snake_case)]
        struct $table {
            $( $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
        }

        impl $table {
            #[allow(non_snake_case)]
            fn load(library: &libloading::Library) -> Result<Self, libloading::Error> {
                // SAFETY: the functions use the declared libheif C ABI, and the
                // library is retained for the life of the loaded table.
                $(let $name = unsafe {
                    *library.get::<unsafe extern "C" fn($($arg),*) $(-> $ret)?>(stringify!($name).as_bytes())?
                };)*
                Ok(Self { $($name,)* })
            }
        }
    };
}

libheif_api! { Api {
    heif_init(*const c_void) -> Status;
    heif_have_decoder_for_format(c_int) -> c_int;
    heif_context_alloc() -> Handle;
    heif_context_free(Handle);
    heif_context_set_max_decoding_threads(Handle, c_int);
    heif_context_read_from_memory_without_copy(Handle, *const c_void, usize, *const c_void) -> Status;
    heif_context_get_primary_image_handle(Handle, *mut Handle) -> Status;
    heif_image_handle_release(Handle);
    heif_image_handle_get_width(Handle) -> c_int;
    heif_image_handle_get_height(Handle) -> c_int;
    heif_image_handle_get_luma_bits_per_pixel(Handle) -> c_int;
    heif_image_handle_get_raw_color_profile_size(Handle) -> usize;
    heif_image_handle_get_raw_color_profile(Handle, *mut c_void) -> Status;
    heif_image_handle_get_nclx_color_profile(Handle, *mut Handle) -> Status;
    heif_nclx_color_profile_free(Handle);
    heif_decode_image(Handle, *mut Handle, c_int, c_int, *const c_void) -> Status;
    heif_image_release(Handle);
    heif_image_get_width(Handle, c_int) -> c_int;
    heif_image_get_height(Handle, c_int) -> c_int;
    heif_image_get_bits_per_pixel_range(Handle, c_int) -> c_int;
    heif_image_get_plane_readonly(Handle, c_int, *mut c_int) -> *const u8;
}}

mod encode;
pub(crate) use encode::{encode, encoder_available};

struct Owned(NonNull<c_void>, Release);

impl Owned {
    fn new(pointer: Handle, release: Release) -> Result<Self, Error> {
        NonNull::new(pointer).map(|pointer| Self(pointer, release)).ok_or_else(|| Error::Invalid("Missing HEIF object".into()))
    }

    fn ptr(&self) -> Handle {
        self.0.as_ptr()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this owns the pointer and the corresponding libheif release function.
        unsafe { (self.1)(self.ptr()) };
    }
}

fn dimensions(width: c_int, height: c_int) -> Result<(u32, u32), Error> {
    if width > 0 && height > 0 && width as u64 * height as u64 <= MAX_PIXELS {
        Ok((width as u32, height as u32))
    } else {
        Err(Error::Invalid("Unsupported HEIF dimensions".into()))
    }
}

struct System {
    library: libloading::Library,
    decoder: Api,
}

fn system() -> Result<&'static System, Error> {
    static API: OnceLock<Result<System, Error>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: this is the system HEIF library, kept loaded for the process.
        let library = unsafe { libloading::Library::new("libheif.so.1") }.map_err(|error| {
            log::debug!("System libheif is unavailable: {error}");
            Error::Unavailable
        })?;
        let decoder = Api::load(&library).map_err(|_| Error::Unavailable)?;
        // SAFETY: null requests libheif's defaults. The library stays loaded for the process.
        unsafe { (decoder.heif_init)(ptr::null()).check()?; }
        Ok(System { library, decoder })
    }).as_ref().map_err(|_| Error::Unavailable)
}

fn decoder() -> Result<&'static Api, Error> {
    let api = &system()?.decoder;
    // SAFETY: this is the codec availability query from the loaded library.
    if unsafe { (api.heif_have_decoder_for_format)(COMPRESSION_HEVC) } == 0 {
        return Err(Error::Unavailable);
    }
    Ok(api)
}

pub(crate) fn available() -> bool {
    decoder().is_ok()
}

fn with_primary<T>(bytes: &[u8], use_image: impl FnOnce(&Api, &Owned) -> Result<T, Error>) -> Result<T, Error> {
    let api = decoder()?;
    // SAFETY: bytes outlives the context and its image handle, both released on exit.
    unsafe {
        let context = Owned::new((api.heif_context_alloc)(), api.heif_context_free)?;
        (api.heif_context_set_max_decoding_threads)(context.ptr(), 2);
        (api.heif_context_read_from_memory_without_copy)(context.ptr(), bytes.as_ptr().cast(), bytes.len(), ptr::null()).check()?;
        let mut primary = ptr::null_mut();
        (api.heif_context_get_primary_image_handle)(context.ptr(), &mut primary).check()?;
        let primary = Owned::new(primary, api.heif_image_handle_release)?;
        dimensions((api.heif_image_handle_get_width)(primary.ptr()), (api.heif_image_handle_get_height)(primary.ptr()))?;
        use_image(api, &primary)
    }
}

pub(crate) fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    with_primary(bytes, |api, primary| {
        // SAFETY: the handle is kept alive by with_primary.
        unsafe { dimensions((api.heif_image_handle_get_width)(primary.ptr()), (api.heif_image_handle_get_height)(primary.ptr())) }
    })
}

pub(super) fn decode(bytes: &[u8]) -> Result<(DynamicImage, Option<Vec<u8>>), Error> {
    with_primary(bytes, |api, primary| {
        // SAFETY: each handle lives until after its borrowed plane or profile is copied.
        unsafe {
            let deep = (api.heif_image_handle_get_luma_bits_per_pixel)(primary.ptr()) > 8;
            let mut image = ptr::null_mut();
            let chroma = if deep { CHROMA_RGB16_LE } else { CHROMA_RGB8 };
            (api.heif_decode_image)(primary.ptr(), &mut image, COLORSPACE_RGB, chroma, ptr::null()).check()?;
            let image = Owned::new(image, api.heif_image_release)?;
            let (width, height) = dimensions((api.heif_image_get_width)(image.ptr(), CHANNEL_INTERLEAVED), (api.heif_image_get_height)(image.ptr(), CHANNEL_INTERLEAVED))?;
            let mut stride = 0;
            let plane = (api.heif_image_get_plane_readonly)(image.ptr(), CHANNEL_INTERLEAVED, &mut stride);
            let row_bytes = width as usize * if deep { 6 } else { 3 };
            if plane.is_null() || stride < row_bytes as c_int {
                return Err(Error::Invalid("Missing HEIF RGB plane".into()));
            }
            let rows = (0..height as usize).map(|y| std::slice::from_raw_parts(plane.add(y * stride as usize), row_bytes));
            let decoded = if deep {
                let bits = (api.heif_image_get_bits_per_pixel_range)(image.ptr(), CHANNEL_INTERLEAVED);
                if !(9..=16).contains(&bits) {
                    return Err(Error::Invalid("Unexpected HEIF sample depth".into()));
                }
                let max = (1u32 << bits) - 1;
                let pixels = rows.flat_map(|row| row.chunks_exact(2).map(|s| {
                    let value = u32::from(u16::from_le_bytes([s[0], s[1]])).min(max);
                    ((value * 65535 + max / 2) / max) as u16
                })).collect();
                ImageBuffer::from_raw(width, height, pixels).map(DynamicImage::ImageRgb16)
            } else {
                ImageBuffer::from_raw(width, height, rows.flatten().copied().collect()).map(DynamicImage::ImageRgb8)
            }.ok_or_else(|| Error::Invalid("Invalid HEIF pixel buffer".into()))?;
            Ok((decoded, profile(api, primary)))
        }
    })
}

fn profile(api: &Api, handle: &Owned) -> Option<Vec<u8>> {
    // SAFETY: libheif writes into a buffer of the queried size or returns an allocated NCLX profile.
    unsafe {
        let len = (api.heif_image_handle_get_raw_color_profile_size)(handle.ptr());
        if (1..=8 * 1024 * 1024).contains(&len) {
            let mut icc = vec![0; len];
            (api.heif_image_handle_get_raw_color_profile)(handle.ptr(), icc.as_mut_ptr().cast()).check().ok()?;
            return Some(icc);
        }
        let mut nclx = ptr::null_mut();
        (api.heif_image_handle_get_nclx_color_profile)(handle.ptr(), &mut nclx).check().ok()?;
        let nclx = Owned::new(nclx, api.heif_nclx_color_profile_free).ok()?;
        let nclx = &*nclx.ptr().cast::<Nclx>();
        // Display P3 with the sRGB transfer function, as in SDR iPhone photos.
        if nclx.version >= 1 && nclx.primaries == 12 && nclx.transfer == 13 {
            return super::space::named_icc(super::output::ColorSpace::DisplayP3);
        }
        None
    }
}
