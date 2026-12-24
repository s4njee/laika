//! Filter capture and descriptive metadata for the portable encoders.

use super::{Encoding, MetadataOptions, MetadataScope};
#[cfg(target_os = "linux")]
use crate::imaging::metadata_file;
use crate::imaging::xmp::Xmp;
use exif::{Context, Field, In, Rational, Tag, Value};
use std::io::{BufReader, Cursor};
use std::path::Path;

pub(super) struct Metadata {
    pub exif: Vec<u8>,
    pub xmp: Vec<u8>,
    #[cfg(target_os = "linux")]
    pub iim: Vec<u8>,
}

pub(super) fn collect(e: &Encoding<'_>, (width, height): (u32, u32)) -> Result<Metadata, String> {
    let options = &e.metadata;
    if options.scope == MetadataScope::None {
        return Ok(Metadata {
            exif: Vec::new(),
            xmp: Vec::new(),
            #[cfg(target_os = "linux")]
            iim: Vec::new(),
        });
    }
    let mut exif = e.source.map_or_else(Vec::new, source_exif);
    exif.retain(|f| allowed(f.tag, options));
    if let Some(location) = e.fields.location {
        exif.retain(|f| f.tag.context() != Context::Gps);
        if !options.strip_location && options.scope != MetadataScope::CopyrightOnly
            && let Some(at) = location.gps
        {
            add_gps(&mut exif, at);
        }
    }
    let mut xmp = Xmp::new();
    let mut iim = Vec::new();
    let source = e.source.and_then(|p| crate::metadata::read_packet(p).ok()).unwrap_or_default();
    let details = e.fields.details.for_export(&source, options);
    if let Some(copyright) = details.get(crate::photo_metadata::Field::Copyright) {
        exif.retain(|f| f.tag != Tag::Copyright);
        if !copyright.is_empty() {
            exif.push(ascii(Tag::Copyright, copyright));
        }
    }
    details.write_xmp(&mut xmp);
    for (field, value) in details.iter() {
        if let Some(dataset) = field.iim() {
            if field == crate::photo_metadata::Field::Creator {
                for creator in value.lines() {
                    add_iim(&mut iim, dataset, creator);
                }
            } else {
                add_iim(&mut iim, dataset, value);
            }
        }
    }
    if options.scope != MetadataScope::CopyrightOnly {
        let fields = &e.fields;
        for (key, dataset, override_value) in [("dc:title", 5, &fields.title), ("dc:description", 120, &fields.caption)] {
            let value = if override_value.is_empty() {
                source.get(key)
            } else {
                Some(override_value.to_owned())
            };
            if let Some(value) = value.filter(|v| !v.is_empty()) {
                xmp.set_text(key, &value);
                add_iim(&mut iim, dataset, &value);
            }
        }
        let keywords = if fields.keywords.is_empty() && !fields.keywords_authoritative {
            crate::keywords::read_metadata_words(
                source.list("dc:subject").unwrap_or_default(),
                source.list("lr:hierarchicalSubject").unwrap_or_default(),
            )
        } else {
            fields.keywords.clone()
        };
        super::set_keyword_metadata(&mut xmp, &keywords, fields.keyword_style);
        for word in crate::keywords::metadata_terms(&keywords, fields.keyword_style) {
            add_iim(&mut iim, 25, &word);
        }
        let rating = if fields.rating > 0 {
            Some(fields.rating.to_string())
        } else {
            source.get("xmp:Rating")
        };
        if let Some(rating) = rating {
            xmp.set("xmp:Rating", &rating);
        }
    }
    #[cfg(target_os = "linux")]
    if !iim.is_empty() {
        let mut header = Vec::new();
        metadata_file::push_iim(&mut header, 1, 90, b"\x1b%G");
        header.extend(iim);
        iim = header;
    }
    exif.push(field(Tag::Orientation, Value::Short(vec![1])));
    if options.scope != MetadataScope::CopyrightOnly {
        exif.push(ascii(Tag::Software, "Laika"));
        exif.push(field(Tag::PixelXDimension, Value::Long(vec![width])));
        exif.push(field(Tag::PixelYDimension, Value::Long(vec![height])));
    }
    let mut writer = exif::experimental::Writer::new();
    for f in &exif {
        writer.push_field(f);
    }
    let mut encoded = Cursor::new(Vec::new());
    writer
        .write(&mut encoded, cfg!(target_endian = "little"))
        .map_err(|e| e.to_string())?;
    Ok(Metadata {
        exif: encoded.into_inner(),
        xmp: xmp.serialize(),
        #[cfg(target_os = "linux")]
        iim,
    })
}

#[cfg(target_os = "linux")]
fn add_iim(out: &mut Vec<u8>, dataset: u8, value: &str) {
    if !value.is_empty() {
        metadata_file::push_iim(out, 2, dataset, value.as_bytes());
    }
}

#[cfg(target_os = "macos")]
fn add_iim(_: &mut Vec<u8>, _: u8, _: &str) {}

fn add_gps(fields: &mut Vec<Field>, at: crate::geo::Gps) {
    let dms = |at: f64| {
        let degrees = at.abs().floor();
        let minutes = (at.abs() - degrees) * 60.0;
        let fractional = (minutes - minutes.floor()) * 60.0;
        Value::Rational(vec![
            Rational::from((degrees as u32, 1)),
            Rational::from((minutes.floor() as u32, 1)),
            Rational::from(((fractional * 1_000_000.0).round() as u32, 1_000_000)),
        ])
    };
    fields.push(ascii(Tag::GPSLatitudeRef, if at.lat < 0.0 { "S" } else { "N" }));
    fields.push(ascii(Tag::GPSLongitudeRef, if at.lon < 0.0 { "W" } else { "E" }));
    fields.push(field(Tag::GPSLatitude, dms(at.lat)));
    fields.push(field(Tag::GPSLongitude, dms(at.lon)));
    if let Some(altitude) = at.altitude {
        fields.push(field(Tag::GPSAltitudeRef, Value::Byte(vec![u8::from(altitude < 0.0)])));
        fields.push(field(Tag::GPSAltitude, Value::Rational(vec![Rational::from(((altitude.abs() * 1000.0).round() as u32, 1000))])));
    }
    if let Some(direction) = at.direction {
        fields.push(ascii(Tag::GPSImgDirectionRef, "T"));
        fields.push(field(Tag::GPSImgDirection, Value::Rational(vec![Rational::from(((direction * 1000.0).round() as u32, 1000))])));
    }
}

fn allowed(tag: Tag, options: &MetadataOptions) -> bool {
    // Dimensions, orientation, offsets and interpreted pixel tags belong to the export.
    // Maker notes can contain private data and offsets relative to the original image.
    if options.scope == MetadataScope::CopyrightOnly {
        return tag == Tag::Copyright;
    }
    if tag.context() == Context::Gps {
        return !options.strip_location;
    }
    if options.strip_personal
        && matches!(
            tag,
            Tag::Artist | Tag::CameraOwnerName | Tag::BodySerialNumber | Tag::LensSerialNumber | Tag::ImageUniqueID | Tag::UserComment
        )
    {
        return false;
    }
    let when = matches!(
        tag,
        Tag::DateTime
            | Tag::DateTimeOriginal
            | Tag::DateTimeDigitized
            | Tag::OffsetTime
            | Tag::OffsetTimeOriginal
            | Tag::OffsetTimeDigitized
            | Tag::SubSecTime
            | Tag::SubSecTimeOriginal
            | Tag::SubSecTimeDigitized
            | Tag::Copyright
            | Tag::Artist
    );
    if when || options.scope == MetadataScope::AllExceptCamera {
        return when;
    }
    matches!(
        tag,
        Tag::Make
            | Tag::Model
            | Tag::ExposureTime
            | Tag::FNumber
            | Tag::ExposureProgram
            | Tag::PhotographicSensitivity
            | Tag::SensitivityType
            | Tag::StandardOutputSensitivity
            | Tag::RecommendedExposureIndex
            | Tag::ISOSpeed
            | Tag::ShutterSpeedValue
            | Tag::ApertureValue
            | Tag::BrightnessValue
            | Tag::ExposureBiasValue
            | Tag::MaxApertureValue
            | Tag::SubjectDistance
            | Tag::MeteringMode
            | Tag::LightSource
            | Tag::Flash
            | Tag::FocalLength
            | Tag::ExposureMode
            | Tag::WhiteBalance
            | Tag::DigitalZoomRatio
            | Tag::FocalLengthIn35mmFilm
            | Tag::SceneCaptureType
            | Tag::GainControl
            | Tag::Contrast
            | Tag::Saturation
            | Tag::Sharpness
            | Tag::SubjectDistanceRange
            | Tag::CameraOwnerName
            | Tag::BodySerialNumber
            | Tag::LensSpecification
            | Tag::LensMake
            | Tag::LensModel
            | Tag::LensSerialNumber
            | Tag::ImageUniqueID
            | Tag::UserComment
    )
}

fn field(tag: Tag, value: Value) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    }
}

fn ascii(tag: Tag, text: &str) -> Field {
    field(tag, Value::Ascii(vec![text.as_bytes().to_vec()]))
}

fn rational(value: f64, denom: u32) -> Rational {
    Rational {
        num: (value.max(0.0) * f64::from(denom)).round() as u32,
        denom,
    }
}

fn source_exif(path: &Path) -> Vec<Field> {
    if let Ok(file) = std::fs::File::open(path)
        && let Ok(exif) = exif::Reader::new().read_from_container(&mut BufReader::new(file))
    {
        return exif.fields().filter(|f| f.ifd_num == In::PRIMARY).cloned().collect();
    }
    // Some RAW containers, including CR3 and RAF, need the platform's metadata reader.
    #[cfg(target_os = "macos")]
    let camera = crate::imaging::macos::camera_info(path);
    #[cfg(target_os = "linux")]
    let camera = crate::imaging::raw::camera(path);
    let Some(cam) = camera else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for (tag, value) in [
        (Tag::Make, cam.camera_make),
        (Tag::Model, cam.camera_model),
        (Tag::DateTimeOriginal, cam.date_time_original),
        (Tag::LensModel, cam.lens_model),
    ] {
        if let Some(value) = value {
            fields.push(ascii(tag, &value));
        }
    }
    for (tag, value) in [
        (Tag::ExposureTime, cam.exposure_time),
        (Tag::FNumber, cam.f_number),
        (Tag::FocalLength, cam.focal_length),
    ] {
        if let Some(value) = value.filter(|value| value.is_finite() && *value > 0.0) {
            fields.push(field(tag, Value::Rational(vec![rational(value, 1_000_000)])));
        }
    }
    if let Some(iso) = cam.iso.filter(|v| v.is_finite() && (1.0..=65535.0).contains(v)) {
        fields.push(field(Tag::PhotographicSensitivity, Value::Short(vec![iso.round() as u16])));
    }
    if let Some((lat, lon)) = cam.gps {
        for (value, tag, reference, positive, negative) in [
            (lat, Tag::GPSLatitude, Tag::GPSLatitudeRef, "N", "S"),
            (lon, Tag::GPSLongitude, Tag::GPSLongitudeRef, "E", "W"),
        ] {
            let degrees = value.abs().floor();
            let minutes = ((value.abs() - degrees) * 60.0).floor();
            let seconds = ((value.abs() - degrees) * 60.0 - minutes) * 60.0;
            fields.push(ascii(reference, if value.is_sign_negative() { negative } else { positive }));
            fields.push(field(
                tag,
                Value::Rational(vec![rational(degrees, 1), rational(minutes, 1), rational(seconds, 10000)]),
            ));
        }
    }
    fields
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::imaging::{
        encode::{self, CatalogFields, Format},
        output::ColorSpace,
    };
    use image::{ImageDecoder, ImageReader};

    #[test]
    fn exports_keep_profiles_and_filter_exif_and_iptc() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.jpg");
        let bytes = crate::imaging::exif::tests::shot_jpeg();
        let mut original = Xmp::new();
        original.set_seq("dc:creator", &["Test photographer".into()]);
        original.set_text("dc:rights", "Copyright Example");
        original.set("photoshop:City", "Reykjavik");
        original.set("photoshop:Headline", "Harbour");
        std::fs::write(
            &source,
            metadata_file::finish_export(bytes, &original.serialize(), &[], &[]).unwrap(),
        )
        .unwrap();
        let pixels = image::ImageBuffer::from_pixel(48, 32, image::Rgb([50000u16, 22000, 10000]));
        for format in [Format::Jpeg, Format::Png, Format::Tiff] {
            let path = tmp.path().join(format!("export.{}", format.extension()));
            let mut options = Encoding {
                format,
                quality: 0.9,
                lossless: false,
                sixteen_bit: format.allows_16_bit(),
                space: ColorSpace::Srgb,
                source: Some(&source),
                metadata: MetadataOptions {
                    scope: MetadataScope::All,
                    strip_location: false,
                    strip_personal: false,
                },
                fields: CatalogFields {
                    title: "Coast".into(),
                    caption: "By the harbour".into(),
                    keywords: vec!["ice".into(), "nótt".into()],
                    rating: 4,
                    ..Default::default()
                },
            };
            let save = |e: &Encoding<'_>| {
                std::fs::write(&path, encode::encode(&pixels, e).unwrap()).unwrap();
                let file = std::fs::File::open(&path).unwrap();
                let data = exif::Reader::new().read_from_container(&mut BufReader::new(file)).unwrap();
                let mut decoder = ImageReader::open(&path).unwrap().into_decoder().unwrap();
                let icc = if format == Format::Tiff {
                    crate::imaging::tiff_xmp::read_tag(&path, 34675).unwrap()
                } else {
                    decoder.icc_profile().unwrap()
                };
                assert!(
                    icc.as_deref()
                        .is_some_and(|profile| moxcms::ColorProfile::new_from_slice(profile).is_ok()),
                    "{format:?}"
                );
                assert_eq!(decoder.dimensions(), (48, 32));
                if format != Format::Jpeg {
                    assert_eq!(image::open(&path).unwrap().into_rgb16(), pixels);
                } else {
                    assert!(
                        image::open(&path)
                            .unwrap()
                            .into_rgb8()
                            .pixels()
                            .any(|p| *p != image::Rgb([0, 0, 0]))
                    );
                }
                (data, crate::metadata::read_packet(&path).unwrap())
            };
            let (exif, doc) = save(&options);
            assert!(exif.get_field(Tag::Make, In::PRIMARY).is_some(), "{format:?}");
            assert!(exif.get_field(Tag::GPSLatitude, In::PRIMARY).is_some(), "{format:?}");
            assert_eq!(exif.get_field(Tag::Orientation, In::PRIMARY).unwrap().value.get_uint(0), Some(1));
            assert_eq!(doc.get("dc:title").as_deref(), Some("Coast"));
            assert_eq!(doc.get("xmp:Rating").as_deref(), Some("4"));
            assert_eq!(doc.list("dc:creator").unwrap(), ["Test photographer"]);
            if format != Format::Png {
                let legacy = metadata_file::read(&path).unwrap().iim.unwrap();
                assert!(
                    metadata_file::iim_fields(&legacy)
                        .iter()
                        .any(|&(r, t, value)| (r, t, value) == (2, 25, "nótt".as_bytes()))
                );
            }

            options.metadata = MetadataOptions {
                scope: MetadataScope::AllExceptCamera,
                strip_location: true,
                strip_personal: true,
            };
            let (exif, doc) = save(&options);
            assert!(exif.get_field(Tag::Make, In::PRIMARY).is_none());
            assert!(exif.get_field(Tag::GPSLatitude, In::PRIMARY).is_none());
            assert!(exif.get_field(Tag::DateTimeOriginal, In::PRIMARY).is_some());
            assert!(doc.get("photoshop:City").is_none());
            assert!(doc.list("dc:creator").is_none());
            assert_eq!(doc.list("dc:subject").unwrap(), ["ice", "nótt"]);

            options.metadata.scope = MetadataScope::CopyrightOnly;
            let (exif, doc) = save(&options);
            assert!(exif.get_field(Tag::DateTimeOriginal, In::PRIMARY).is_none());
            assert_eq!(doc.get("dc:rights").as_deref(), Some("Copyright Example"));
            assert!(doc.get("dc:title").is_none());
            assert!(doc.get("xmp:Rating").is_none());
        }
    }

    #[test]
    fn imports_legacy_iptc_only_and_can_clear_it_with_xmp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.jpg");
        let mut iim = Vec::new();
        metadata_file::push_iim(&mut iim, 2, 5, b"Glacier lagoon");
        metadata_file::push_iim(&mut iim, 2, 120, b"Ice at dawn");
        metadata_file::push_iim(&mut iim, 2, 25, b"ice");
        // Create the fixture without an XMP segment.
        let bytes = metadata_file::finish_export(crate::imaging::exif::tests::shot_jpeg(), &[], &iim, &[]).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let (original, _) = crate::metadata::read(&path, None).unwrap();
        assert_eq!(original.title, "Glacier lagoon");
        assert_eq!(original.caption, "Ice at dawn");
        assert_eq!(original.keywords, ["ice"]);
        crate::metadata::write(&path, &crate::metadata::Managed::default(), None).unwrap();
        let (cleared, _) = crate::metadata::read(&path, None).unwrap();
        assert!(cleared.title.is_empty() && cleared.caption.is_empty() && cleared.keywords.is_empty());
        assert_eq!(metadata_file::read(&path).unwrap().iim.as_deref(), Some(iim.as_slice()));
    }
}
