//! Destination descriptions are safe to keep in preferences. Login details are separate.

use std::{collections::HashSet, path::PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Target {
    Folder { folder: PathBuf },
    S3 { url: String, region: String },
    Sftp { url: String, fingerprint: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destination {
    pub id: Uuid,
    pub name: String,
    pub target: Target,
    #[serde(default)]
    pub approval: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destinations {
    pub destinations: Vec<Destination>,
}

impl Destinations {
    pub(crate) fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        self.destinations.len() <= 100
            && self.destinations.iter().all(|dest| {
                !dest.id.is_nil()
                    && ids.insert(dest.id)
                    && !dest.name.trim().is_empty()
                    && dest.name.len() <= 100
                    && !dest.name.chars().any(char::is_control)
                    && dest.target.valid()
            })
    }
}

impl Target {
    pub(super) fn identity(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("a destination description");
        format!("{:x}", Sha256::digest(bytes))
    }

    pub(crate) fn remote(&self) -> bool {
        !matches!(self, Self::Folder { .. })
    }

    pub(crate) fn location(&self) -> String {
        match self {
            Self::Folder { folder } => folder.display().to_string(),
            Self::S3 { url, .. } | Self::Sftp { url, .. } => url.clone(),
        }
    }

    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Folder { folder } => folder.is_absolute(),
            Self::S3 { url, region } => {
                uri(url, "https").is_some_and(|url| {
                    url.path_segments()
                        .and_then(|mut segments| segments.next())
                        .is_some_and(bucket)
                }) && (1..=64).contains(&region.len())
                    && region
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            }
            Self::Sftp { url, fingerprint } => {
                uri(url, "sftp").is_some() && host_key(fingerprint).is_some()
            }
        }
    }
}

pub(crate) fn uri(input: &str, scheme: &str) -> Option<Url> {
    if input.len() > 1600
        || input
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || input.contains(['\\', '%', '@'])
    {
        return None;
    }
    // Disallow URL normalization from changing which prefix the user approves.
    let (_, rest) = input.split_once("://")?;
    let (_, path) = rest.split_once('/')?;
    if path.trim_end_matches('/').split('/').any(|segment| {
        segment == "."
            || segment == ".."
            || !segment
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
    }) || path.contains("//")
    {
        return None;
    }
    let url = Url::parse(input).ok()?;
    (url.scheme() == scheme
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn bucket(text: &str) -> bool {
    (3..=63).contains(&text.len())
        && text
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        && text
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && text
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
}

pub(crate) fn host_key(text: &str) -> Option<[u8; 32]> {
    STANDARD_NO_PAD
        .decode(text.strip_prefix("SHA256:")?.trim_end_matches('='))
        .ok()?
        .try_into()
        .ok()
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Login {
    pub user: String,
    pub secret: String,
}

impl Login {
    pub(crate) fn valid(&self) -> bool {
        !self.user.is_empty()
            && self.user.len() <= 512
            && !self.user.contains(':')
            && !self.user.chars().any(char::is_control)
            && !self.secret.is_empty()
            && self.secret.len() <= 4096
            && !self.secret.chars().any(char::is_control)
    }
}

impl Destination {
    pub(crate) fn approved(&self) -> bool {
        self.approval.as_ref() == Some(&self.target)
    }
}

pub(crate) fn keychain_key(dest: &Destination) -> String {
    format!(
        "dev.laika.app.publish/{}/{}",
        dest.id,
        dest.target.identity()
    )
}

pub(crate) fn keychain_error() -> String {
    "Couldn’t access the saved login. Unlock the system keychain or update the destination’s credentials.".into()
}
