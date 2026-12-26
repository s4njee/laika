//! Regional presentation of camera-local timestamps and metric GPS data.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Weekday};
use std::sync::LazyLock;

macro_rules! choices {
    ($name:ident { $($variant:ident => ($id:literal, $label:literal)),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum $name { $($variant),+ }

        impl $name {
            pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[$(($id, $label)),+];
            pub(crate) const IDS: &'static [&'static str] = &[$($id),+];

            pub(crate) fn id(self) -> &'static str {
                match self { $(Self::$variant => $id),+ }
            }

            pub(crate) fn from_id(id: &str) -> Option<Self> {
                match id { $($id => Some(Self::$variant)),+, _ => None }
            }
        }
    };
}

pub(crate) use choices;

choices!(DateOrder {
    System => ("system", "System"),
    MonthDayYear => ("mdy", "Month / Day / Year"),
    DayMonthYear => ("dmy", "Day / Month / Year"),
    YearMonthDay => ("ymd", "Year / Month / Day"),
});

choices!(TimeFormat {
    System => ("system", "System"),
    Twelve => ("12h", "12-hour"),
    TwentyFour => ("24h", "24-hour"),
});

choices!(WeekStart {
    System => ("system", "System"),
    Monday => ("monday", "Monday"),
    Tuesday => ("tuesday", "Tuesday"),
    Wednesday => ("wednesday", "Wednesday"),
    Thursday => ("thursday", "Thursday"),
    Friday => ("friday", "Friday"),
    Saturday => ("saturday", "Saturday"),
    Sunday => ("sunday", "Sunday"),
});

choices!(Distance {
    System => ("system", "System"),
    Metric => ("metric", "Kilometres and metres"),
    Imperial => ("imperial", "Miles and feet"),
});

choices!(Altitude {
    System => ("system", "System"),
    Metres => ("metres", "Metres"),
    Feet => ("feet", "Feet"),
});

choices!(Welcome {
    Empty => ("empty", "When the catalog is empty"),
    Always => ("always", "At every launch"),
    Never => ("never", "Never"),
});

choices!(UiLanguage {
    System => ("system", "System"),
    Uk => ("en_GB", "English (UK)"),
    Us => ("en_US", "English (US)"),
});

impl DateOrder {
    pub(crate) fn date(self, date: NaiveDate) -> String {
        let pattern = match self {
            Self::DayMonthYear => "%-d %b %Y",
            Self::MonthDayYear => "%b %-d, %Y",
            Self::YearMonthDay | Self::System => "%Y-%m-%d",
        };
        date.format(pattern).to_string()
    }

    pub(crate) fn filename(self, date: NaiveDate) -> String {
        let pattern = match self {
            Self::DayMonthYear => "%d%m%Y",
            Self::MonthDayYear => "%m%d%Y",
            Self::YearMonthDay | Self::System => "%Y%m%d",
        };
        date.format(pattern).to_string()
    }

    pub(crate) fn weekday(self, date: NaiveDate) -> String {
        format!("{} {}", date.format("%a"), self.date(date))
    }

    pub(crate) fn range(self, first: NaiveDate, last: NaiveDate) -> String {
        if first == last {
            self.date(first)
        } else {
            format!("{} – {}", self.date(first), self.date(last))
        }
    }
}

impl WeekStart {
    fn from_weekday(day: Weekday) -> Self {
        match day {
            Weekday::Mon => Self::Monday,
            Weekday::Tue => Self::Tuesday,
            Weekday::Wed => Self::Wednesday,
            Weekday::Thu => Self::Thursday,
            Weekday::Fri => Self::Friday,
            Weekday::Sat => Self::Saturday,
            Weekday::Sun => Self::Sunday,
        }
    }

    pub(crate) fn offset(self) -> usize {
        match self {
            Self::System | Self::Monday => 0,
            Self::Tuesday => 1,
            Self::Wednesday => 2,
            Self::Thursday => 3,
            Self::Friday => 4,
            Self::Saturday => 5,
            Self::Sunday => 6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) order: DateOrder,
    pub(crate) time: TimeFormat,
    pub(crate) week: WeekStart,
    pub(crate) distance: Distance,
    pub(crate) altitude: Altitude,
}

impl Region {
    pub(crate) fn timestamp(self, time: NaiveDateTime) -> String {
        let pattern = if self.time == TimeFormat::Twelve {
            "%-I:%M %p"
        } else {
            "%H:%M"
        };
        format!(
            "{} · {}",
            self.order.date(time.date()),
            time.format(pattern)
        )
    }

    pub(crate) fn distance_label(self, km: f64) -> String {
        if self.distance == Distance::Imperial {
            let miles = km / 1.609_344;
            if miles >= 1.0 {
                format!("{miles:.0} mi")
            } else {
                format!("{:.0} ft", km * 1000.0 / 0.3048)
            }
        } else if km >= 1.0 {
            format!("{km:.0} km")
        } else {
            format!("{:.0} m", km * 1000.0)
        }
    }

    pub(crate) fn altitude_label(self, metres: f64) -> String {
        if self.altitude == Altitude::Feet {
            format!("{:.0} ft", metres / 0.3048)
        } else {
            format!("{metres:.0} m")
        }
    }
}

struct System {
    region: Region,
    language: UiLanguage,
}

impl System {
    fn from_locale(locale: &str, preferred_language: &str) -> Self {
        let territory = |value: &str| {
            value
                .split(['-', '_', '.', '@'])
                .skip(1)
                .find(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_uppercase()))
                .map(str::to_owned)
        };
        let fallback_us = locale == "C" || locale == "POSIX" || locale.starts_with("C.");
        let country = territory(locale);
        let country = country
            .as_deref()
            .unwrap_or(if fallback_us { "US" } else { "" });
        let uk = country == "GB";
        let us = matches!(country, "US" | "LR" | "MM");
        let order = match country {
            "US" | "PH" => DateOrder::MonthDayYear,
            "CA" | "CN" | "JP" | "KR" | "SE" | "TW" | "HU" | "LT" => DateOrder::YearMonthDay,
            _ => DateOrder::DayMonthYear,
        };
        let language = match territory(preferred_language).as_deref() {
            Some("US") => UiLanguage::Us,
            Some("GB" | "IE" | "AU" | "NZ" | "ZA") => UiLanguage::Uk,
            _ if uk => UiLanguage::Uk,
            _ => UiLanguage::Us,
        };
        Self {
            region: Region {
                order,
                time: if matches!(country, "US" | "CA" | "AU" | "NZ" | "PH" | "IN") {
                    TimeFormat::Twelve
                } else {
                    TimeFormat::TwentyFour
                },
                week: if matches!(country, "US" | "CA" | "JP" | "PH") {
                    WeekStart::Sunday
                } else {
                    WeekStart::Monday
                },
                distance: if us || uk {
                    Distance::Imperial
                } else {
                    Distance::Metric
                },
                altitude: if us { Altitude::Feet } else { Altitude::Metres },
            },
            language,
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn posix_language() -> String {
    ["LC_ALL", "LANGUAGE", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .map_or_else(
            || "C".into(),
            |value| value.split(':').next().unwrap_or("C").to_owned(),
        )
}

#[cfg(target_os = "linux")]
fn system() -> System {
    let language = posix_language();
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "C".into());
    let mut result = System::from_locale(&locale, &language);
    let Ok(output) = std::process::Command::new("locale")
        .args(["-k", "LC_TIME", "LC_MEASUREMENT"])
        .output()
    else {
        return result;
    };
    if !output.status.success() {
        return result;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |key: &str| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value.trim_matches('"')))
    };
    if let Some(format) = field("d_fmt") {
        let first = format.split('%').skip(1).find_map(|part| {
            match part
                .trim_start_matches(['E', 'O', '-', '_', '0'])
                .chars()
                .next()?
            {
                'd' | 'e' => Some(DateOrder::DayMonthYear),
                'm' | 'b' | 'B' | 'D' => Some(DateOrder::MonthDayYear),
                'y' | 'Y' | 'F' => Some(DateOrder::YearMonthDay),
                _ => None,
            }
        });
        if let Some(order) = first {
            result.region.order = order;
        }
    }
    if let Some(format) = field("t_fmt") {
        result.region.time =
            if format.contains("%I") || format.contains("%l") || format.contains("%r") {
                TimeFormat::Twelve
            } else {
                TimeFormat::TwentyFour
            };
    }
    if let Some(day) =
        field("week-1stday").and_then(|day| NaiveDate::parse_from_str(day, "%Y%m%d").ok())
        && let Some(offset) = field("first_weekday")
            .and_then(|offset| offset.parse::<u64>().ok())
            .filter(|offset| (1..=7).contains(offset))
        && let Some(first) = day.checked_add_days(chrono::Days::new(offset - 1))
    {
        result.region.week = WeekStart::from_weekday(first.weekday());
    }
    match field("measurement") {
        Some("2") => {
            result.region.distance = Distance::Imperial;
            result.region.altitude = Altitude::Feet;
        }
        Some("1") => {
            let measurement = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
                .into_iter()
                .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
            result.region.distance = if measurement.is_some_and(|code| code.contains("_GB")) {
                Distance::Imperial
            } else {
                Distance::Metric
            };
            result.region.altitude = Altitude::Metres;
        }
        _ => {}
    }
    result
}

#[cfg(target_os = "macos")]
fn system() -> System {
    use objc2_foundation::{NSCalendar, NSDateFormatter, NSLocale, NSString};

    let locale = NSLocale::currentLocale();
    let id = locale.localeIdentifier().to_string();
    let preferred = NSLocale::preferredLanguages()
        .firstObject()
        .map(|value| value.to_string())
        .unwrap_or_else(|| id.clone());
    let mut result = System::from_locale(&id, &preferred);
    let pattern = |template: &str| {
        NSDateFormatter::dateFormatFromTemplate_options_locale(
            &NSString::from_str(template),
            0,
            Some(&locale),
        )
        .map(|pattern| pattern.to_string())
    };
    if let Some(date) = pattern("yMd") {
        result.region.order = date
            .chars()
            .find_map(|c| match c {
                'd' => Some(DateOrder::DayMonthYear),
                'M' | 'L' => Some(DateOrder::MonthDayYear),
                'y' => Some(DateOrder::YearMonthDay),
                _ => None,
            })
            .unwrap_or(result.region.order);
    }
    if let Some(time) = pattern("jm") {
        result.region.time = if time.contains(['h', 'K']) {
            TimeFormat::Twelve
        } else {
            TimeFormat::TwentyFour
        };
    }
    let days = [
        Weekday::Sun,
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
    ];
    if let Some(day) = days.get(
        NSCalendar::currentCalendar()
            .firstWeekday()
            .saturating_sub(1),
    ) {
        result.region.week = WeekStart::from_weekday(*day);
    }
    if !locale.usesMetricSystem() {
        result.region.distance = Distance::Imperial;
        result.region.altitude = Altitude::Feet;
    }
    result
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn system() -> System {
    System::from_locale(&posix_language(), &posix_language())
}

static SYSTEM: LazyLock<System> = LazyLock::new(system);

impl crate::settings::Prefs {
    pub(crate) fn region(&self) -> Region {
        use crate::settings::*;
        let system = SYSTEM.region;
        let order = self.value(&DATE_ORDER);
        let time = self.value(&TIME_FORMAT);
        let week = self.value(&WEEK_START);
        let distance = self.value(&DISTANCE_UNITS);
        let altitude = self.value(&ALTITUDE_UNITS);
        Region {
            order: if order == DateOrder::System {
                system.order
            } else {
                order
            },
            time: if time == TimeFormat::System {
                system.time
            } else {
                time
            },
            week: if week == WeekStart::System {
                system.week
            } else {
                week
            },
            distance: if distance == Distance::System {
                system.distance
            } else {
                distance
            },
            altitude: if altitude == Altitude::System {
                system.altitude
            } else {
                altitude
            },
        }
    }

    pub(crate) fn language(&self) -> UiLanguage {
        match self.value(&crate::settings::UI_LANGUAGE) {
            UiLanguage::System => SYSTEM.language,
            language => language,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::*;

    #[test]
    fn general_region_formats_camera_local_data_and_export_tokens() {
        let mut prefs = Prefs::default();
        prefs.set(&DATE_ORDER, DateOrder::DayMonthYear);
        prefs.set(&TIME_FORMAT, TimeFormat::Twelve);
        prefs.set(&WEEK_START, WeekStart::Sunday);
        prefs.set(&DISTANCE_UNITS, Distance::Imperial);
        prefs.set(&ALTITUDE_UNITS, Altitude::Feet);
        let region = prefs.region();
        let capture =
            crate::capture_time::CaptureTime::parse_metadata("2026-04-17T18:04:00+14:00").unwrap();
        assert_eq!(capture.formatted(region), "17 Apr 2026 · 6:04 PM");
        assert_eq!(region.order.date(capture.date()), "17 Apr 2026");
        assert_eq!(region.week.offset(), 6);
        assert_eq!(region.distance_label(1.609_344), "1 mi");
        assert_eq!(region.distance_label(0.3048), "1000 ft");
        assert_eq!(region.altitude_label(-30.48), "-100 ft");

        let mut catalog = crate::catalog::Catalog::sample();
        let id = catalog.photos()[0].id;
        catalog.photo_mut(id).set_capture_time(Some(capture));
        let mut item = crate::export::Item::from_catalog(&catalog, id);
        item.date_order = region.order;
        let settings = crate::export::ExportSettings {
            template: "{date}".into(),
            ..Default::default()
        };
        let planned = crate::export::plan(&settings, &[item])
            .pop()
            .flatten()
            .unwrap();
        assert_eq!(planned.file_stem().unwrap(), "17042026");
    }

    #[test]
    fn general_region_infers_language_and_regional_defaults_independently() {
        let us = System::from_locale("en_US.UTF-8", "en-GB");
        assert_eq!(us.language, UiLanguage::Uk);
        assert_eq!(us.region.order, DateOrder::MonthDayYear);
        assert_eq!(us.region.week, WeekStart::Sunday);
        let gb = System::from_locale("en_GB", "en-US");
        assert_eq!(gb.language, UiLanguage::Us);
        assert_eq!(gb.region.order, DateOrder::DayMonthYear);
        assert_eq!(gb.region.week, WeekStart::Monday);
    }
}
