//! The camera's local clock and, when known, its offset from UTC. A clock reading
//! without an offset keeps its calendar date wherever the catalog is opened.

use std::time::SystemTime;

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureTime {
    local: NaiveDateTime,
    offset_seconds: Option<i32>,
}

impl CaptureTime {
    pub fn from_local_seconds(seconds: i64, offset_seconds: Option<i32>) -> Option<Self> {
        let local = DateTime::from_timestamp(seconds, 0)?.naive_utc();
        if local.year() < 1 {
            return None;
        }
        Some(Self { local, offset_seconds: offset_seconds.filter(|&s| FixedOffset::east_opt(s).is_some()) })
    }

    pub fn from_utc_seconds(seconds: i64, offset_seconds: Option<i32>) -> Option<Self> {
        let offset_seconds = offset_seconds.filter(|&s| FixedOffset::east_opt(s).is_some());
        Self::from_local_seconds(seconds.checked_add(i64::from(offset_seconds.unwrap_or(0)))?, offset_seconds)
    }

    pub fn from_exif(original: &str, offset: Option<&str>, gps_utc: Option<i64>) -> Option<Self> {
        let local = NaiveDateTime::parse_from_str(original.trim(), "%Y:%m:%d %H:%M:%S").ok()?;
        Self::from_local_seconds(local.and_utc().timestamp(), offset.and_then(exif_offset))
            .map(|capture| capture.with_gps_offset(gps_utc))
    }

    /// ISO timestamps from catalog imports, video files, and the RAW decoder.
    pub fn parse_metadata(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Ok(instant) = DateTime::parse_from_rfc3339(value) {
            return Self::from_utc_seconds(instant.timestamp(), Some(instant.offset().local_minus_utc()));
        }
        ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
            .into_iter().find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
            .and_then(|local| Self::from_local_seconds(local.and_utc().timestamp(), None))
            .or_else(|| Self::from_exif(value, None, None))
    }

    /// Infer a zone only from a complete GPS timestamp close to a real clock offset.
    /// The short tolerance allows for a GPS fix recorded shortly before the shutter.
    pub fn with_gps_offset(mut self, gps_utc: Option<i64>) -> Self {
        if self.offset_seconds.is_none()
            && let Some(diff) = gps_utc.and_then(|utc| self.local_seconds().checked_sub(utc))
            && (-12 * 3600 - 90..=14 * 3600 + 90).contains(&diff)
        {
            let nearest = (diff + 450).div_euclid(900) * 900;
            if (nearest - diff).abs() <= 90 {
                self.offset_seconds = Some(nearest as i32);
            }
        }
        self
    }

    pub fn from_file_time(time: SystemTime) -> Option<Self> {
        let unix = match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).ok()?,
            Err(e) => i64::try_from(e.duration().as_secs()).ok()?.checked_neg()?
                - i64::from(e.duration().subsec_nanos() > 0),
        };
        let local = DateTime::from_timestamp(unix, 0)?.with_timezone(&Local);
        Self::from_utc_seconds(unix, Some(local.offset().local_minus_utc()))
    }

    pub fn local_seconds(self) -> i64 {
        self.local.and_utc().timestamp()
    }

    pub fn offset_seconds(self) -> Option<i32> {
        self.offset_seconds
    }

    pub fn order_seconds(self) -> i64 {
        self.local_seconds() - i64::from(self.offset_seconds.unwrap_or(0))
    }

    pub(crate) fn local_clock(self) -> NaiveDateTime {
        self.local
    }

    pub(crate) fn xmp_date(self) -> String {
        if let Some(offset) = self.offset_seconds.and_then(FixedOffset::east_opt)
            && let Some(zoned) = self.local.and_local_timezone(offset).single()
        {
            return zoned.to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        }
        self.local.format("%Y-%m-%dT%H:%M:%S").to_string()
    }

    pub(crate) fn formatted(self, region: crate::region::Region) -> String {
        region.timestamp(self.local)
    }

    pub fn date(self) -> NaiveDate {
        self.local.date()
    }

    pub fn day(self, starts_at_four: bool) -> NaiveDate {
        let date = self.date();
        if starts_at_four && self.local.hour() < 4 { date.pred_opt().unwrap_or(date) } else { date }
    }

    pub fn display_fields(time: Option<Self>) -> (String, i64) {
        time.map_or_else(|| ("Unknown".into(), 0), |time| {
            (time.local.format("%b %-d, %Y · %H:%M").to_string(), time.order_seconds())
        })
    }
}

pub(crate) fn exif_offset(offset: &str) -> Option<i32> {
    let [sign, h1, h2, b':', m1, m2] = *offset.trim().as_bytes() else { return None };
    let number = |a: u8, b: u8| (a.is_ascii_digit() && b.is_ascii_digit()).then(|| i32::from(a - b'0') * 10 + i32::from(b - b'0'));
    let (hours, minutes) = (number(h1, h2)?, number(m1, m2)?);
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    let seconds = hours * 3600 + minutes * 60;
    match sign { b'+' => Some(seconds), b'-' => Some(-seconds), _ => None }
}

pub fn gps_utc(date: &str, clock: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(date.trim(), "%Y:%m:%d")
        .or_else(|_| NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")).ok()?;
    let time = NaiveTime::parse_from_str(clock.trim(), "%H:%M:%S%.f").ok()?;
    Some(date.and_time(time).and_utc().timestamp())
}

pub(crate) fn utc_timestamp(value: &str) -> Option<i64> {
    DateTime::<FixedOffset>::parse_from_rfc3339(value).ok().map(|date| date.timestamp())
}
