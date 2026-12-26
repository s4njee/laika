//! JPEG XL export through libjxl.

use gamut_core::{Dimensions, EncodeImage, ImageRef, Rgb8, Rgba8, Rgba16};
use gamut_jxl::{ColorSpec, Container, Distance, Effort, JxlEncoder};

use super::{Encoding, samples};
use crate::imaging::{output::Rgb16, space::named_icc};

pub(super) fn encode(
    image: &Rgb16,
    alpha: Option<&[u16]>,
    e: &Encoding,
) -> Result<Vec<u8>, String> {
    let (width, height) = image.dimensions();
    let dims = Dimensions { width, height };
    let encoder = if e.lossless {
        JxlEncoder::lossless()
    } else {
        let q = e.quality.clamp(0.0, 1.0) * 100.0;
        // Match libjxl's quality scale, with zero distance reserved for explicit lossless.
        let distance = if q >= 30.0 {
            0.1 + (100.0 - q) * 0.09
        } else {
            (53.0 / 3000.0) * q * q - (23.0 / 20.0) * q + 25.0
        };
        JxlEncoder::lossy(Distance::new(distance).map_err(|error| error.to_string())?)
    };
    let profile = named_icc(e.space).ok_or("Colour profile unavailable")?;
    let encoder = encoder
        .with_effort(Effort::Hare)
        .with_color(ColorSpec::Icc(profile))
        .with_container(Container::IsoBmff);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let encoder = {
        let metadata = super::portable_metadata::collect(e, (width, height))?;
        let encoder = if metadata.exif.is_empty() {
            encoder
        } else {
            encoder.with_exif(&metadata.exif)
        };
        if metadata.xmp.is_empty() {
            encoder
        } else {
            encoder.with_xmp(std::str::from_utf8(&metadata.xmp).map_err(|error| error.to_string())?)
        }
    };
    let encoded = match (e.sixteen_bit, alpha) {
        (true, None) => ImageRef::<gamut_core::Rgb16>::new(image.as_raw(), dims)
            .and_then(|pixels| encoder.encode_to_vec(pixels)),
        (true, Some(alpha)) => {
            let rgba: Vec<_> = image
                .pixels()
                .zip(alpha)
                .flat_map(|(pixel, &a)| {
                    if a == 0 {
                        [0; 4]
                    } else {
                        [pixel[0], pixel[1], pixel[2], a]
                    }
                })
                .collect();
            ImageRef::<Rgba16>::new(&rgba, dims).and_then(|pixels| encoder.encode_to_vec(pixels))
        }
        (false, None) => {
            let rgb = samples(image, None, false, false, u16::to_ne_bytes);
            ImageRef::<Rgb8>::new(&rgb, dims).and_then(|pixels| encoder.encode_to_vec(pixels))
        }
        (false, Some(alpha)) => {
            let rgba = samples(image, Some(alpha), false, false, u16::to_ne_bytes);
            ImageRef::<Rgba8>::new(&rgba, dims).and_then(|pixels| encoder.encode_to_vec(pixels))
        }
    };
    encoded.map_err(|error| format!("JPEG XL encoder: {error}"))
}
