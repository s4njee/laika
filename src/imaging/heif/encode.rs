//! Optional Linux HEVC encoder symbols from the same libheif used for import.

use super::{
    CHANNEL_INTERLEAVED, CHROMA_RGB8, COLORSPACE_RGB, COMPRESSION_HEVC, Error, Handle, Owned,
    Status, system,
};
use crate::imaging::{encode::sample8, output::Rgb16};
use std::ffi::{c_char, c_int, c_void};
use std::ptr;
use std::sync::OnceLock;

#[repr(C)]
struct Writer {
    version: c_int,
    write: unsafe extern "C" fn(Handle, *const c_void, usize, *mut c_void) -> Status,
}

libheif_api! { Encoder {
    heif_have_encoder_for_format(c_int) -> c_int;
    heif_context_get_encoder_for_format(Handle, c_int, *mut Handle) -> Status;
    heif_encoder_set_lossy_quality(Handle, c_int) -> Status;
    heif_encoder_release(Handle);
    heif_image_create(c_int, c_int, c_int, c_int, *mut Handle) -> Status;
    heif_image_add_plane(Handle, c_int, c_int, c_int, c_int) -> Status;
    heif_image_get_plane(Handle, c_int, *mut c_int) -> *mut u8;
    heif_image_set_raw_color_profile(Handle, *const c_char, *const c_void, usize) -> Status;
    heif_context_encode_image(Handle, Handle, Handle, *const c_void, *mut Handle) -> Status;
    heif_context_add_exif_metadata(Handle, Handle, *const c_void, c_int) -> Status;
    heif_context_add_XMP_metadata(Handle, Handle, *const c_void, c_int) -> Status;
    heif_context_write(Handle, *mut Writer, *mut c_void) -> Status;
}}

fn encoder() -> Option<&'static Encoder> {
    static API: OnceLock<Option<Encoder>> = OnceLock::new();
    let system = system().ok()?;
    let api = API
        .get_or_init(|| Encoder::load(&system.library).ok())
        .as_ref()?;
    // SAFETY: libheif is initialized, and the loaded table is from that library.
    (unsafe { (api.heif_have_encoder_for_format)(COMPRESSION_HEVC) } != 0).then_some(api)
}

pub(crate) fn encoder_available() -> bool {
    encoder().is_some()
}

pub(crate) fn encode(
    image: &Rgb16,
    quality: f32,
    profile: &[u8],
    exif: &[u8],
    xmp: &[u8],
) -> Result<Vec<u8>, String> {
    let api = encoder().ok_or("HEIC export requires a system libheif HEVC encoder.")?;
    let system = system().map_err(message)?;
    let handles = &system.decoder;
    let (w, h) = image.dimensions();
    let width = c_int::try_from(w).map_err(|_| "HEIC image is too wide")?;
    let height = c_int::try_from(h).map_err(|_| "HEIC image is too tall")?;
    let exif_len = c_int::try_from(exif.len()).map_err(|_| "HEIC EXIF data is too large")?;
    let xmp_len = c_int::try_from(xmp.len()).map_err(|_| "HEIC XMP data is too large")?;

    // SAFETY: the context owns the encoded image. All source planes and metadata
    // are live during their calls, and the writer's Vec is borrowed synchronously.
    unsafe {
        let context = Owned::new((handles.heif_context_alloc)(), handles.heif_context_free)
            .map_err(message)?;
        let mut codec = ptr::null_mut();
        (api.heif_context_get_encoder_for_format)(context.ptr(), COMPRESSION_HEVC, &mut codec)
            .check()
            .map_err(message)?;
        let codec = Owned::new(codec, api.heif_encoder_release).map_err(message)?;
        (api.heif_encoder_set_lossy_quality)(
            codec.ptr(),
            (quality.clamp(0.0, 1.0) * 100.0).round() as c_int,
        )
        .check()
        .map_err(message)?;

        let mut picture = ptr::null_mut();
        (api.heif_image_create)(width, height, COLORSPACE_RGB, CHROMA_RGB8, &mut picture)
            .check()
            .map_err(message)?;
        let picture = Owned::new(picture, handles.heif_image_release).map_err(message)?;
        (api.heif_image_add_plane)(picture.ptr(), CHANNEL_INTERLEAVED, width, height, 8)
            .check()
            .map_err(message)?;
        let mut stride = 0;
        let plane = (api.heif_image_get_plane)(picture.ptr(), CHANNEL_INTERLEAVED, &mut stride);
        let row_bytes = w as usize * 3;
        if plane.is_null() || stride < 0 || (stride as usize) < row_bytes {
            return Err("Missing HEIC RGB plane".into());
        }
        for (y, source) in image.as_raw().chunks_exact(row_bytes).enumerate() {
            let row = std::slice::from_raw_parts_mut(plane.add(y * stride as usize), row_bytes);
            for (byte, &sample) in row.iter_mut().zip(source) {
                *byte = sample8(sample);
            }
        }
        (api.heif_image_set_raw_color_profile)(
            picture.ptr(),
            c"prof".as_ptr(),
            profile.as_ptr().cast(),
            profile.len(),
        )
        .check()
        .map_err(message)?;

        let mut encoded = ptr::null_mut();
        (api.heif_context_encode_image)(
            context.ptr(),
            picture.ptr(),
            codec.ptr(),
            ptr::null(),
            &mut encoded,
        )
        .check()
        .map_err(message)?;
        let encoded = Owned::new(encoded, handles.heif_image_handle_release).map_err(message)?;
        if exif_len != 0 {
            (api.heif_context_add_exif_metadata)(
                context.ptr(),
                encoded.ptr(),
                exif.as_ptr().cast(),
                exif_len,
            )
            .check()
            .map_err(message)?;
        }
        if xmp_len != 0 {
            (api.heif_context_add_XMP_metadata)(
                context.ptr(),
                encoded.ptr(),
                xmp.as_ptr().cast(),
                xmp_len,
            )
            .check()
            .map_err(message)?;
        }

        let mut writer = Writer {
            version: 1,
            write: write_chunk,
        };
        let mut bytes = Vec::new();
        (api.heif_context_write)(context.ptr(), &mut writer, ptr::from_mut(&mut bytes).cast())
            .check()
            .map_err(message)?;
        Ok(bytes)
    }
}

unsafe extern "C" fn write_chunk(
    _: Handle,
    data: *const c_void,
    len: usize,
    user: *mut c_void,
) -> Status {
    // SAFETY: the caller passes the live output Vec and borrows this chunk for the call.
    let output = unsafe { &mut *user.cast::<Vec<u8>>() };
    if output.try_reserve(len).is_err() {
        return Status {
            code: 6,
            subcode: 0,
            message: c"Could not allocate HEIC output".as_ptr(),
        };
    }
    if len != 0 {
        output.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast(), len) });
    }
    Status {
        code: 0,
        subcode: 0,
        message: c"Success".as_ptr(),
    }
}

fn message(error: Error) -> String {
    match error {
        Error::Unavailable => "HEIC export requires a system libheif HEVC encoder.".into(),
        Error::Invalid(reason) => format!("HEIC encoder: {reason}"),
    }
}
