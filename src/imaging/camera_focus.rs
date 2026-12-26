//! Recorded autofocus coordinates for formats with explicit pixel positions, plus the separate
//! EXIF subject-location fallback. Points are normalized in the decoder's EXIF orientation.

use std::{fs::File, io::BufReader, path::Path};

use exif::{In, Tag, Value};

use super::{
    geometry::{Crop, Warp},
    orientation::Orientation,
};

mod cr3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub x: f32,
    pub y: f32,
    pub subject: bool,
}

pub(crate) fn read(path: &Path) -> Vec<Point> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cr3"))
    {
        return cr3::read(path).unwrap_or_default();
    }
    File::open(path)
        .ok()
        .and_then(|file| {
            exif::Reader::new()
                .read_from_container(&mut BufReader::new(file))
                .ok()
        })
        .map_or_else(Vec::new, |data| read_points(&data))
}

fn read_points(exif: &exif::Exif) -> Vec<Point> {
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let text = |tag| match field(tag)? {
        Value::Ascii(values) => std::str::from_utf8(values.first()?).ok(),
        _ => None,
    };
    let manufacturer = text(Tag::Make).unwrap_or_default().to_ascii_lowercase();
    let mut points = match field(Tag::MakerNote) {
        Some(Value::Undefined(note, offset)) if manufacturer.starts_with("canon") => {
            let model = text(Tag::Model).unwrap_or_default();
            if !model.contains("EOS") || note.len() < 2 {
                Vec::new()
            } else {
                canon(
                    &Tiff {
                        data: exif.buf(),
                        little: exif.little_endian(),
                    },
                    *offset as usize,
                )
            }
        }
        Some(Value::Undefined(note, _)) if manufacturer.starts_with("nikon") => {
            nikon(note).into_iter().collect()
        }
        _ => Vec::new(),
    };
    if points.is_empty() {
        let subject = field(Tag::SubjectLocation).or_else(|| field(Tag::SubjectArea));
        let x = subject.and_then(|value| value.get_uint(0));
        let y = subject.and_then(|value| value.get_uint(1));
        let w = field(Tag::PixelXDimension)
            .or_else(|| field(Tag::ImageWidth))
            .and_then(|v| v.get_uint(0));
        let h = field(Tag::PixelYDimension)
            .or_else(|| field(Tag::ImageLength))
            .and_then(|v| v.get_uint(0));
        if let (Some(x), Some(y), Some(w), Some(h)) = (x, y, w, h)
            && let Some(point) = position(x as f32, y as f32, w as f32, h as f32, true)
        {
            points.push(point);
        }
    }
    orient(
        &mut points,
        field(Tag::Orientation)
            .and_then(|v| v.get_uint(0))
            .map(u64::from),
    );
    points
}

fn orient(points: &mut [Point], code: Option<u64>) {
    let orientation = Orientation::from_code(code.unwrap_or(1));
    for point in points {
        let (x, y) = orientation.centered(point.x - 0.5, point.y - 0.5);
        (point.x, point.y) = (x + 0.5, y + 0.5);
    }
}

fn position(x: f32, y: f32, w: f32, h: f32, subject: bool) -> Option<Point> {
    if w <= 0.0 || h <= 0.0 || !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
        return None;
    }
    Some(Point {
        x: x / w,
        y: y / h,
        subject,
    })
}

pub(crate) fn to_crop(points: &[Point], warp: &Warp, crop: &Crop) -> Vec<Point> {
    let (w, h) = warp.size();
    points
        .iter()
        .filter_map(|point| {
            let (x, y) = warp.to_canvas(point.x * warp.w, point.y * warp.h, crop.angle);
            position(
                x - crop.left * w,
                y - crop.top * h,
                (crop.right - crop.left) * w,
                (crop.bottom - crop.top) * h,
                point.subject,
            )
        })
        .collect()
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn embedded(data: &'a [u8]) -> Option<(Self, usize)> {
        let little = match data.get(..4)? {
            b"II\x2a\0" => true,
            b"MM\0\x2a" => false,
            _ => return None,
        };
        let tiff = Self { data, little };
        let start = tiff.u32(4)? as usize;
        Some((tiff, start))
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn block(&self, ifd: usize, tag: u16, kind: u16) -> Option<&'a [u8]> {
        let count = usize::from(self.u16(ifd)?);
        let start = ifd.checked_add(2)?;
        self.data.get(start..start.checked_add(count * 12)?)?;
        for row in (start..).step_by(12).take(count) {
            if self.u16(row)? != tag || self.u16(row + 2)? != kind {
                continue;
            }
            let unit = if kind == 3 || kind == 8 { 2 } else { 1 };
            let bytes = (self.u32(row + 4)? as usize).checked_mul(unit)?;
            let at = if bytes <= 4 {
                row + 8
            } else {
                self.u32(row + 8)? as usize
            };
            return self.data.get(at..at.checked_add(bytes)?);
        }
        None
    }
}

/// Canon EOS AFInfo stores coordinates from the centre, with y increasing upwards.
fn canon(tiff: &Tiff, offset: usize) -> Vec<Point> {
    [0x3c, 0x26, 0x12]
        .into_iter()
        .find_map(|tag| {
            let record = tiff
                .block(offset, tag, 3)
                .or_else(|| tiff.block(offset, tag, 8))?;
            canon_points(
                &Tiff {
                    data: record,
                    little: tiff.little,
                },
                tag == 0x12,
            )
        })
        .unwrap_or_default()
}

fn canon_points(tiff: &Tiff, older: bool) -> Option<Vec<Point>> {
    let word = |i| tiff.u16(i * 2);
    if !older && word(1)? == 0 {
        return None;
    }
    let base = if older { 0 } else { 2 };
    let count = usize::from(word(base)?);
    let width = f32::from(word(4 + base)?);
    let height = f32::from(word(5 + base)?);
    let x_start = 8 + count * base;
    let mask = x_start + count * 2;
    tiff.u16((mask + count.div_ceil(16).checked_sub(1)?) * 2)?;
    let points: Vec<_> = (0..count)
        .filter_map(|index| {
            if word(mask + index / 16)? & (1 << (index % 16)) == 0 {
                return None;
            }
            let x = f32::from(word(x_start + index)? as i16);
            let y = f32::from(word(x_start + count + index)? as i16);
            position(width / 2.0 + x, height / 2.0 - y, width, height, false)
        })
        .collect();
    (!points.is_empty()).then_some(points)
}

/// Nikon type 3 notes embed their own TIFF. Skip phase-detect records that contain point IDs
/// but no positions and records where the camera says the coordinate fields are absent.
fn nikon(note: &[u8]) -> Option<Point> {
    if !note.starts_with(b"Nikon\0\x02") {
        return None;
    }
    let (tiff, ifd) = Tiff::embedded(note.get(10..)?)?;
    let record = tiff.block(ifd, 0x00b7, 7)?;
    let at = match record.get(..4)? {
        b"0100" if record.get(4) == Some(&1) => 0x10,
        b"0101" if record.get(4) == Some(&1) => 0x46,
        b"0300" if record.get(7) == Some(&1) => 0x2a,
        b"0400" | b"0401" | b"0402" if record.get(7) == Some(&1) => 0x3e,
        _ => return None,
    };
    let record = Tiff {
        data: record,
        little: tiff.little,
    };
    let [w, h, x, y] = [at, at + 2, at + 4, at + 6].map(|i| record.u16(i).map(f32::from));
    let (x, y) = (x?, y?);
    if x == 0.0 && y == 0.0 {
        return None;
    }
    position(x, y, w?, h?, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewing_aids_camera_focus_keeps_camera_and_subject_coordinates_distinct() {
        let mut record: Vec<u16> = vec![50, 2, 2, 2, 4000, 2000, 4000, 2000];
        record.extend([1, 1, 1, 1, 0, 800, 0, (-400i16) as u16, 2]);
        let data: Vec<_> = record.into_iter().flat_map(u16::to_le_bytes).collect();
        let points = canon_points(
            &Tiff {
                data: &data,
                little: true,
            },
            false,
        )
        .unwrap();
        assert_eq!(
            points,
            [Point {
                x: 0.7,
                y: 0.7,
                subject: false
            }]
        );

        let fields: Vec<_> = [
            (Tag::PixelXDimension, Value::Long(vec![4000])),
            (Tag::PixelYDimension, Value::Long(vec![2000])),
            (Tag::SubjectArea, Value::Short(vec![1200, 1000, 300, 400])),
            (Tag::Orientation, Value::Short(vec![6])),
        ]
        .into_iter()
        .map(|(tag, value)| exif::Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        })
        .collect();
        let mut writer = exif::experimental::Writer::new();
        for field in &fields {
            writer.push_field(field);
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        writer.write(&mut bytes, true).unwrap();
        let subject = read_points(&exif::Reader::new().read_raw(bytes.into_inner()).unwrap());
        assert_eq!(
            subject,
            [Point {
                x: 0.5,
                y: 0.3,
                subject: true
            }]
        );
        let mut settings = super::super::Settings::default();
        settings.orientation = Orientation::Clockwise;
        let (width, height) = (2000.0, 4000.0);
        let warp = Warp::new(&settings, None, None, width, height);
        let crop = Crop {
            left: 0.3,
            right: 0.8,
            ..Crop::default()
        };
        let marked = to_crop(&subject, &warp, &crop);
        assert!(
            (marked[0].x - 0.8).abs() < 0.001 && (marked[0].y - 0.5).abs() < 0.001,
            "{marked:?}"
        );
        let off_frame = Crop {
            right: 0.4,
            ..Crop::default()
        };
        assert!(to_crop(&subject, &warp, &off_frame).is_empty());
    }
}
