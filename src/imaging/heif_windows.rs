//! HEIC through the optional Windows Imaging Component HEIF and HEVC codecs.

use std::ptr;
use std::sync::OnceLock;
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HGLOBAL, RPC_E_CHANGED_MODE},
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat24bppRGB,
            IWICBitmapFrameDecode, IWICImagingFactory, WICBitmapDitherTypeNone,
            WICBitmapEncoderCacheInMemory, WICBitmapPaletteTypeCustom,
            WICDecodeMetadataCacheOnDemand,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IStream, STREAM_SEEK_END, STREAM_SEEK_SET,
                StructuredStorage::{CreateStreamOnHGlobal, PROPBAG2},
            },
            Variant::{VARIANT, VT_R4},
        },
    },
    core::{Error, PWSTR, Result as WinResult, w},
};

use super::{encode::sample8, output::Rgb16};

struct Apartment(bool);

impl Apartment {
    fn enter() -> WinResult<Self> {
        // SAFETY: initialization and its corresponding release use the calling thread.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok()?;
        Ok(Self(true))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: this guard owns one initialization on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn wic<T>(operation: impl FnOnce(&IWICImagingFactory) -> WinResult<T>) -> WinResult<T> {
    let _apartment = Apartment::enter()?;
    // SAFETY: COM is initialized and all WIC objects are released before the apartment.
    let factory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
    operation(&factory)
}

pub(super) fn encoder_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| encode(&Rgb16::new(128, 128), 0.75).is_ok())
}

pub(super) fn encode(image: &Rgb16, quality: f32) -> Result<Vec<u8>, String> {
    let (width, height) = image.dimensions();
    let stride = width.checked_mul(3).ok_or("HEIC image is too wide")?;
    u32::try_from(image.as_raw().len()).map_err(|_| "HEIC image is too large")?;
    let rgb: Vec<_> = image.as_raw().iter().copied().map(sample8).collect();
    wic(|factory| unsafe {
        // WIC copies the input pixels and holds its stream until both commits return.
        let source = factory.CreateBitmapFromMemory(
            width,
            height,
            &GUID_WICPixelFormat24bppRGB,
            stride,
            &rgb,
        )?;
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatHeif, ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderCacheInMemory)?;
        let mut frame = None;
        let mut options = None;
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or_else(|| Error::from_hresult(E_FAIL))?;
        if let Some(options) = &options {
            let property = PROPBAG2 {
                pstrName: PWSTR(w!("ImageQuality").as_ptr().cast_mut()),
                ..Default::default()
            };
            let mut value = VARIANT::default();
            let fields = &mut *value.Anonymous.Anonymous;
            fields.vt = VT_R4;
            fields.Anonymous.fltVal = quality.clamp(0.0, 1.0);
            options.Write(1, &property, &value)?;
        }
        // HEVC is the HEIF encoder's default compression.
        frame.Initialize(options.as_ref())?;
        frame.WriteSource(&source, ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
        let mut len = 0;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
        let len = u32::try_from(len).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut data = vec![0; len as usize];
        let mut read = 0;
        stream
            .Read(data.as_mut_ptr().cast(), len, Some(&mut read))
            .ok()?;
        if read != len {
            return Err(Error::from_hresult(E_FAIL));
        }
        Ok(data)
    })
    .map_err(|error| format!("HEIC encoder: {error}"))
}

fn stream_frame(
    factory: &IWICImagingFactory,
    bytes: &[u8],
) -> WinResult<(IStream, IWICBitmapFrameDecode)> {
    let len = u32::try_from(bytes.len()).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
    // SAFETY: the stream copies the bytes before creating and returning the decoder frame.
    unsafe {
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let mut written = 0;
        stream
            .Write(bytes.as_ptr().cast(), len, Some(&mut written))
            .ok()?;
        if written != len {
            return Err(Error::from_hresult(E_FAIL));
        }
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        Ok((stream, decoder.GetFrame(0)?))
    }
}

fn frame_size(frame: &IWICBitmapFrameDecode) -> WinResult<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: the live frame supplies the two dimensions.
    unsafe {
        frame.GetSize(&mut width, &mut height)?;
    }
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 120_000_000 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    Ok((width, height))
}

pub(super) fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    wic(|factory| {
        let (_stream, frame) = stream_frame(factory, bytes)?;
        frame_size(&frame)
    })
    .ok()
}

pub(super) fn decode(bytes: &[u8]) -> Result<(image::DynamicImage, Option<Vec<u8>>), String> {
    wic(|factory| {
        let (_stream, frame) = stream_frame(factory, bytes)?;
        let (width, height) = frame_size(&frame)?;
        // SAFETY: the frame stays live through colour context retrieval and conversion.
        unsafe {
            let icc = (|| {
                let mut count = 0;
                frame.GetColorContexts(&mut [], &mut count).ok()?;
                if !(1..=32).contains(&count) {
                    return None;
                }
                let mut contexts = (0..count)
                    .map(|_| factory.CreateColorContext().map(Some))
                    .collect::<WinResult<Vec<_>>>()
                    .ok()?;
                frame.GetColorContexts(&mut contexts, &mut count).ok()?;
                for profile in contexts.into_iter().flatten() {
                    let mut len = 0;
                    if profile.GetProfileBytes(&mut [], &mut len).is_ok()
                        && (1..=8 * 1024 * 1024).contains(&len)
                    {
                        let mut data = vec![0; len as usize];
                        profile.GetProfileBytes(&mut data, &mut len).ok()?;
                        return Some(data);
                    }
                }
                None
            })();
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat24bppRGB,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let stride = width * 3;
            let mut pixels = vec![0; stride as usize * height as usize];
            converter.CopyPixels(ptr::null(), stride, &mut pixels)?;
            let picture = image::RgbImage::from_raw(width, height, pixels)
                .ok_or_else(|| Error::from_hresult(E_FAIL))?;
            Ok((image::DynamicImage::ImageRgb8(picture), icc))
        }
    })
    .map_err(|error| error.to_string())
}
