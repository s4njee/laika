//! What a file's EXIF says of the shot, read from the file's bytes with the `exif` crate:
//! for where ImageIO isn't there to ask (as `macos::camera_info` does on a Mac).

use std::io::Cursor;

use exif::{In, Tag, Value};

use super::lens::ShotInfo;
use crate::capture_time::{self, CaptureTime};

/// The camera and lens, how the shot was exposed, and when and where it was taken. Whatever
/// the file doesn't say is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    pub iso: Option<f64>,
    pub f_number: Option<f64>,
    /// In seconds.
    pub exposure_time: Option<f64>,
    /// In millimetres, and the same on a 36 × 24 mm frame.
    pub focal_length: Option<f64>,
    pub focal_length_35: Option<f64>,
    /// In metres.
    pub subject_distance: Option<f64>,
    pub lens_model: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    /// The camera's own clock, as EXIF writes it: `2026:09:28 19:00:00`.
    pub date_time_original: Option<String>,
    pub capture_time: Option<CaptureTime>,
    /// Latitude and longitude in degrees, north and east positive.
    pub gps: Option<(f64, f64)>,
    pub gps_altitude: Option<f64>,
    pub gps_direction: Option<f64>,
}

/// Read the EXIF in a JPEG, PNG or TIFF file's bytes. `None` when it has none that can be
/// read.
pub fn read(bytes: &[u8]) -> Option<Shot> {
    let exif = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)).ok()?;
    shot(&exif)
}

#[cfg(target_os = "linux")]
pub fn read_file(path: &std::path::Path) -> Option<Shot> {
    let file = std::fs::File::open(path).ok()?;
    let exif = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)).ok()?;
    shot(&exif)
}

fn shot(exif: &exif::Exif) -> Option<Shot> {
    let value = |tag: Tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);
    let number = |tag: Tag| match value(tag)? {
        Value::Rational(v) => v.first().map(|r| r.to_f64()),
        Value::SRational(v) => v.first().map(|r| r.to_f64()),
        other => other.get_uint(0).map(f64::from),
    }
    .filter(|v| v.is_finite());
    let text = |tag: Tag| match value(tag)? {
        Value::Ascii(lines) => {
            let text = String::from_utf8_lossy(lines.first()?).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    };
    // Degrees, minutes and seconds, and which side of the equator or of Greenwich.
    let degrees = |tag: Tag, side: Tag, negative: &str| {
        let Value::Rational(parts) = value(tag)? else { return None };
        let at = parts.first()?.to_f64() + parts.get(1).map_or(0.0, |m| m.to_f64() / 60.0) + parts.get(2).map_or(0.0, |s| s.to_f64() / 3600.0);
        at.is_finite().then(|| if text(side).as_deref() == Some(negative) { -at } else { at })
    };
    let original = text(Tag::DateTimeOriginal);
    let gps_utc = (|| {
        let Value::Rational(parts) = value(Tag::GPSTimeStamp)? else { return None };
        let [hours, minutes, seconds] = parts.as_slice() else { return None };
        let clock = format!("{:02}:{:02}:{:02}", hours.to_f64() as u32, minutes.to_f64() as u32, seconds.to_f64() as u32);
        capture_time::gps_utc(&text(Tag::GPSDateStamp)?, &clock)
    })();
    let capture_time = original.as_deref().and_then(|date| {
        CaptureTime::from_exif(date, text(Tag::OffsetTimeOriginal).as_deref(), gps_utc)
    });
    Some(Shot {
        iso: number(Tag::PhotographicSensitivity),
        f_number: number(Tag::FNumber),
        exposure_time: number(Tag::ExposureTime),
        focal_length: number(Tag::FocalLength),
        focal_length_35: number(Tag::FocalLengthIn35mmFilm).filter(|f| *f > 0.0),
        subject_distance: number(Tag::SubjectDistance).filter(|d| *d > 0.0),
        lens_model: text(Tag::LensModel),
        camera_make: text(Tag::Make),
        camera_model: text(Tag::Model),
        date_time_original: original.or_else(|| text(Tag::DateTime)),
        capture_time,
        gps_altitude: number(Tag::GPSAltitude).map(|v| if number(Tag::GPSAltitudeRef) == Some(1.0) { -v } else { v }),
        gps_direction: number(Tag::GPSImgDirection),
        gps: degrees(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S").zip(degrees(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W")),
    })
}

impl Shot {
    /// What the lens profile is looked up with (as `macos::shot_info` gives it). `None`
    /// when the file names neither a camera nor a lens.
    pub fn info(&self) -> Option<ShotInfo> {
        let (make, model) = (self.camera_make.clone().unwrap_or_default(), self.camera_model.clone().unwrap_or_default());
        // Some cameras repeat the make in the model.
        let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) { model } else { format!("{make} {model}") };
        let shot = ShotInfo {
            camera: camera.trim().to_string(),
            lens: self.lens_model.clone().unwrap_or_default(),
            focal: self.focal_length.map(|f| f as f32).filter(|f| *f > 0.0),
            focal35: self.focal_length_35.map(|f| f as f32),
            aperture: self.f_number.map(|f| f as f32).filter(|f| *f > 0.0),
            distance: self.subject_distance.map(|d| d as f32),
            built_in: false,
        };
        (!shot.camera.is_empty() || !shot.lens.is_empty()).then_some(shot)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use exif::experimental::Writer;
    use exif::{Field, Rational};

    use super::*;

    /// A small JPEG that says how it was shot: with a Fuji and its 23 mm at ƒ/2.8 and
    /// 1/250 s, ISO 400, on 28 September 2026 at 19:00, at 64.05° N, 16.18° W.
    pub(crate) fn shot_jpeg() -> Vec<u8> {
        let rational = |num: u32, denom: u32| Value::Rational(vec![Rational { num, denom }]);
        let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
        let dms = |d: u32, m: u32, s: u32| Value::Rational(vec![Rational { num: d, denom: 1 }, Rational { num: m, denom: 1 }, Rational { num: s, denom: 1 }]);
        let fields: Vec<Field> = [
            (Tag::Make, ascii("FUJIFILM")),
            (Tag::Model, ascii("X100V")),
            (Tag::LensModel, ascii("FUJINON 23mm F2")),
            (Tag::PhotographicSensitivity, Value::Short(vec![400])),
            (Tag::FNumber, rational(28, 10)),
            (Tag::ExposureTime, rational(1, 250)),
            (Tag::FocalLength, rational(23, 1)),
            (Tag::FocalLengthIn35mmFilm, Value::Short(vec![35])),
            (Tag::DateTimeOriginal, ascii("2026:09:28 19:00:00")),
            (Tag::GPSLatitudeRef, ascii("N")),
            (Tag::GPSLatitude, dms(64, 3, 0)),
            (Tag::GPSLongitudeRef, ascii("W")),
            (Tag::GPSLongitude, dms(16, 10, 48)),
        ]
        .into_iter()
        .map(|(tag, value)| Field { tag, ifd_num: In::PRIMARY, value })
        .collect();
        jpeg_with_exif(&fields)
    }

    pub(crate) fn capture_jpeg(offset: Option<&str>) -> Vec<u8> {
        let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
        let stamp = Value::Rational([10, 40, 10].map(|num| Rational {num, denom: 1}).to_vec());
        let mut fields = vec![
            (Tag::DateTimeOriginal, ascii("2026:10:04 00:10:12")),
            (Tag::GPSDateStamp, ascii("2026:10:03")),
            (Tag::GPSTimeStamp, stamp),
        ];
        if let Some(offset) = offset {
            fields.push((Tag::OffsetTimeOriginal, ascii(offset)));
        }
        let fields: Vec<_> = fields.into_iter().map(|(tag, value)| Field { tag, ifd_num: In::PRIMARY, value }).collect();
        jpeg_with_exif(&fields)
    }

    fn jpeg_with_exif(fields: &[Field]) -> Vec<u8> {
        let mut writer = Writer::new();
        for field in fields {
            writer.push_field(field);
        }
        let mut tiff = Cursor::new(Vec::new());
        writer.write(&mut tiff, false).unwrap();
        let mut jpeg = Cursor::new(Vec::new());
        image::RgbImage::from_fn(48, 32, |x, y| image::Rgb([x as u8 * 5, y as u8 * 7, 90])).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        // The EXIF goes in a block of its own, ahead of the JPEG's own data.
        let exif = [b"Exif\0\0".as_slice(), tiff.get_ref()].concat();
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend(((exif.len() + 2) as u16).to_be_bytes());
        out.extend(exif);
        out.extend_from_slice(&jpeg.get_ref()[2..]);
        out
    }

    #[test]
    fn a_files_exif_is_read_from_its_bytes() {
        let shot = read(&shot_jpeg()).expect("the file has EXIF");
        assert_eq!((shot.iso, shot.f_number, shot.exposure_time, shot.focal_length, shot.focal_length_35), (Some(400.0), Some(2.8), Some(0.004), Some(23.0), Some(35.0)));
        assert_eq!((shot.camera_make.as_deref(), shot.camera_model.as_deref(), shot.lens_model.as_deref()), (Some("FUJIFILM"), Some("X100V"), Some("FUJINON 23mm F2")));
        assert_eq!(shot.date_time_original.as_deref(), Some("2026:09:28 19:00:00"));
        let (latitude, longitude) = shot.gps.expect("where it was taken");
        assert!((latitude - 64.05).abs() < 1e-9 && (longitude + 16.18).abs() < 1e-9, "{latitude}, {longitude}");
        let info = shot.info().expect("a camera and a lens to look a profile up with");
        assert_eq!((info.camera.as_str(), info.lens.as_str(), info.focal, info.focal35, info.aperture), ("FUJIFILM X100V", "FUJINON 23mm F2", Some(23.0), Some(35.0), Some(2.8)));
        // A picture that says nothing of itself, and what is no picture.
        let mut plain = Cursor::new(Vec::new());
        image::RgbImage::new(8, 8).write_to(&mut plain, image::ImageFormat::Png).unwrap();
        assert!(read(plain.get_ref()).is_none() && read(b"not a picture").is_none());
    }
}
