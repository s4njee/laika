//! Release metadata from the public Laika GitHub repository.

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::{Prefs, UPDATE_CHANNEL, UPDATE_SKIPPED_NIGHTLY, UPDATE_SKIPPED_STABLE};

pub(super) const NOTES_LIMIT: usize = 24_000;
pub(crate) const PACKAGE_LIMIT: u64 = 512 * 1024 * 1024;
const SUFFIXES: &[&str] = &[
    "-macos-universal.dmg",
    "-macos-arm64.dmg",
    "-macos-x64.dmg",
    "-macos-arm64.zip",
    "-macos-x64.zip",
    "-linux-x64.AppImage",
    "-linux-x64.tar.gz",
    "-windows-x64.zip",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Channel {
    Stable,
    Nightly,
}

impl Channel {
    pub(super) fn selected(prefs: &Prefs) -> Self {
        if prefs.get(&UPDATE_CHANNEL) == "nightly" {
            Self::Nightly
        } else {
            Self::Stable
        }
    }

    pub(super) fn skip_key(self) -> &'static crate::settings::Setting<Option<String>> {
        match self {
            Self::Stable => &UPDATE_SKIPPED_STABLE,
            Self::Nightly => &UPDATE_SKIPPED_NIGHTLY,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Asset {
    pub name: String,
    pub size: u64,
    pub digest: String,
}

impl Asset {
    pub(crate) fn valid(&self) -> bool {
        self.name.len() <= 180
            && package_version(&self.name).is_some()
            && (1..=PACKAGE_LIMIT).contains(&self.size)
            && self.digest.strip_prefix("sha256:").is_some_and(|hash| {
                hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }

    fn from_api(asset: &Value) -> Option<Self> {
        let asset = Self {
            name: asset["name"].as_str()?.into(),
            size: asset["size"].as_u64()?,
            digest: asset["digest"].as_str()?.into(),
        };
        asset.valid().then_some(asset)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Release {
    pub tag: String,
    pub version: String,
    pub notes: String,
    pub asset: Option<Asset>,
}

impl Release {
    pub(crate) fn valid(&self) -> bool {
        let Ok(version) = Version::parse(&self.version) else {
            return false;
        };
        self.version.len() <= 120
            && self.notes.len() <= NOTES_LIMIT
            && match self.channel() {
                Channel::Stable => {
                    version.pre.is_empty() && self.tag.strip_prefix('v') == Some(&self.version)
                }
                Channel::Nightly => nightly_id(&version).is_some(),
            }
            && self.asset.as_ref().is_none_or(|asset| {
                asset.valid() && package_version(&asset.name).is_some_and(|v| v == version)
            })
    }

    pub(super) fn channel(&self) -> Channel {
        if self.tag == "nightly" {
            Channel::Nightly
        } else {
            Channel::Stable
        }
    }

    pub(super) fn page(&self) -> String {
        format!("https://github.com/s4njee/laika/releases/tag/{}", self.tag)
    }

    pub(super) fn from_old_tag(tag: &str) -> Option<Self> {
        let release = Self {
            tag: tag.into(),
            version: tag.strip_prefix('v')?.into(),
            notes: String::new(),
            asset: None,
        };
        release.valid().then_some(release)
    }

    pub(super) fn newer_than(&self, current: &Version) -> bool {
        let Ok(version) = Version::parse(&self.version) else {
            return false;
        };
        if self.channel() == Channel::Stable {
            return version.cmp_precedence(current).is_gt();
        }
        let core = |v: &Version| (v.major, v.minor, v.patch);
        match core(&version).cmp(&core(current)) {
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Equal => match (nightly_id(&version), nightly_id(current)) {
                // The rolling feed is authoritative when a second commit ships on the same day.
                (Some((day, revision)), Some((old, installed))) => {
                    day > old || (day == old && !revision.eq_ignore_ascii_case(installed))
                }
                (Some(_), None) => true,
                _ => false,
            },
        }
    }

    pub(super) fn title(&self) -> String {
        match self.channel() {
            Channel::Stable => format!("Laika {}", self.version),
            Channel::Nightly => format!("Laika Nightly · {}", self.version),
        }
    }

    fn from_api(value: &Value, channel: Channel, preferred_suffixes: &[&str]) -> Option<Self> {
        if value["draft"].as_bool()? {
            return None;
        }
        let tag = value["tag_name"].as_str()?;
        let assets = value["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let version = match channel {
            Channel::Stable if !value["prerelease"].as_bool()? => {
                Version::parse(tag.strip_prefix('v')?).ok()?
            }
            Channel::Nightly if tag == "nightly" => assets
                .iter()
                .filter_map(|asset| package_version(asset["name"].as_str()?))
                .filter(|version| nightly_id(version).is_some())
                .max_by(|a, b| a.cmp_precedence(b))?,
            _ => return None,
        };
        let asset = preferred_suffixes.iter().find_map(|suffix| {
            assets.iter().filter_map(Asset::from_api).find(|asset| {
                asset.name.ends_with(*suffix)
                    && package_version(&asset.name).as_ref() == Some(&version)
            })
        });
        let notes = value["body"].as_str().unwrap_or_default();
        let release = Self {
            tag: tag.into(),
            version: version.to_string(),
            notes: notes[..notes.floor_char_boundary(notes.len().min(NOTES_LIMIT))].into(),
            asset,
        };
        release.valid().then_some(release)
    }
}

fn package_version(name: &str) -> Option<Version> {
    let name = name.strip_prefix("Laika-")?;
    let version = SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))?;
    Version::parse(version).ok()
}

fn nightly_id(version: &Version) -> Option<(chrono::NaiveDate, &str)> {
    let mut fields = version.pre.as_str().split('.');
    if fields.next()? != "nightly" {
        return None;
    }
    let date = fields.next()?;
    let revision = fields.next()?;
    if date.len() != 8
        || !(7..=40).contains(&revision.len())
        || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        || fields.next().is_some()
    {
        return None;
    }
    Some((
        chrono::NaiveDate::parse_from_str(date, "%Y%m%d").ok()?,
        revision,
    ))
}

pub(super) fn latest(
    feed: &Value,
    channel: Channel,
    preferred_suffixes: &[&str],
) -> Option<Release> {
    match channel {
        Channel::Stable => feed
            .as_array()?
            .iter()
            .filter_map(|release| Release::from_api(release, channel, preferred_suffixes))
            .max_by(|a, b| {
                let a = Version::parse(&a.version).expect("validated release");
                let b = Version::parse(&b.version).expect("validated release");
                a.cmp_precedence(&b)
            }),
        Channel::Nightly => Release::from_api(feed, channel, preferred_suffixes),
    }
}
