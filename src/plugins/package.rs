use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use laika_plugin::{Guest, MAX_MODULE_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::{Host, Url};

const MAX_MANIFEST_BYTES: usize = 16 * 1024;
pub(crate) const MAX_INSTALLED: usize = 100;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Permission {
    Metadata { field: String },
    Catalog,
    Export { endpoint: String },
}

impl Permission {
    pub(crate) fn disclosure(&self) -> String {
        match self {
            Self::Metadata { field } => format!("Write the “{field}” field in the Metadata panel."),
            Self::Catalog => "Set ratings and add keywords on the selected photos.".into(),
            Self::Export { endpoint } => format!(
                "Send developed JPEGs and your IP address to {endpoint}. Images are limited to 2048 pixels on the long edge and omit camera and descriptive metadata."
            ),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub api: u8,
    pub id: String,
    pub name: String,
    pub permission: Permission,
}

impl Manifest {
    fn validate(&self) -> Result<(), String> {
        if self.api != 1 {
            return Err("This package requires an unsupported plug-in API version.".into());
        }
        if self.id.is_empty()
            || self.id.len() > 96
            || !self.id.as_bytes()[0].is_ascii_lowercase()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        {
            return Err("A plug-in ID must start with a lowercase ASCII letter and use at most 96 lowercase letters, digits, periods, or hyphens.".into());
        }
        if !valid_text(&self.name, 100) {
            return Err("A plug-in name must contain 1–100 bytes of plain text.".into());
        }
        match &self.permission {
            Permission::Metadata { field } if !valid_text(field, 100) => {
                Err("A field name must contain 1–100 bytes of plain text.".into())
            }
            Permission::Export { endpoint } if endpoint_url(endpoint).is_none() => {
                Err("Enter an HTTPS URL or an HTTP URL on a numeric loopback address, without credentials, query, or fragment.".into())
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value.trim() == value
        && !value.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(crate) fn endpoint_url(endpoint: &str) -> Option<Url> {
    if endpoint.len() > 2048
        || endpoint
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
    {
        return None;
    }
    let (_, tail) = endpoint.split_once("://")?;
    let authority = tail.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(endpoint).ok()?;
    let allowed = match (url.scheme(), url.host()?) {
        ("https", _) => true,
        ("http", Host::Ipv4(ip)) => ip.is_loopback(),
        ("http", Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    (allowed
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Installed {
    pub manifest: Manifest,
    pub sha256: String,
    pub enabled: bool,
}

impl Installed {
    pub(crate) fn guest(&self, preferences: &Path) -> Result<Guest, String> {
        let bytes = read(&module_path(preferences, &self.sha256)?, MAX_MODULE_BYTES)?;
        if digest(&bytes) != self.sha256 {
            return Err(
                "The installed plug-in has changed. Review and approve its package again.".into(),
            );
        }
        Guest::compile(&bytes)
    }

    pub(crate) fn endpoint(&self) -> Option<Url> {
        match &self.manifest.permission {
            Permission::Export { endpoint } => endpoint_url(endpoint),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, try_from = "RegistryDocument")]
pub(crate) struct Registry {
    entries: Vec<Installed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryDocument {
    entries: Vec<Installed>,
}

impl TryFrom<RegistryDocument> for Registry {
    type Error = String;

    fn try_from(document: RegistryDocument) -> Result<Self, String> {
        let mut seen = BTreeSet::new();
        if document.entries.len() > MAX_INSTALLED {
            return Err("Too many installed plug-ins.".into());
        }
        for entry in &document.entries {
            entry.manifest.validate()?;
            if !valid_digest(&entry.sha256) || !seen.insert(&entry.manifest.id) {
                return Err("Invalid or duplicate plug-in approval.".into());
            }
        }
        Ok(Self {
            entries: document.entries,
        })
    }
}

impl Registry {
    pub(crate) fn entries(&self) -> &[Installed] {
        &self.entries
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Installed> {
        self.entries.iter().find(|entry| entry.manifest.id == id)
    }

    pub(crate) fn approve(&mut self, entry: Installed) -> bool {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|row| row.manifest.id == entry.manifest.id)
        {
            *existing = entry;
        } else if self.entries.len() < MAX_INSTALLED {
            self.entries.push(entry);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn revoke(&mut self, id: &str) -> bool {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.manifest.id == id)
        {
            entry.enabled = false;
            true
        } else {
            false
        }
    }
}

pub(crate) struct Package {
    pub manifest: Manifest,
    bytes: Vec<u8>,
}

impl Package {
    pub(crate) fn read(directory: &Path) -> Result<Self, String> {
        let mut manifest: Manifest =
            serde_json::from_slice(&read(&directory.join("plugin.json"), MAX_MANIFEST_BYTES)?)
                .map_err(|error| format!("Invalid plugin.json: {error}"))?;
        manifest.validate()?;
        if let Permission::Export { endpoint } = &mut manifest.permission {
            *endpoint = endpoint_url(endpoint).expect("validated endpoint").into();
        }
        let bytes = read(&directory.join("plugin.wasm"), MAX_MODULE_BYTES)?;
        Guest::compile(&bytes)?;
        Ok(Self { manifest, bytes })
    }

    pub(crate) fn install(self, preferences: &Path) -> Result<Installed, String> {
        let sha256 = digest(&self.bytes);
        let path = module_path(preferences, &sha256)?;
        let directory = path.parent().expect("managed plug-in directory");
        fs::create_dir_all(directory).map_err(storage_error)?;
        let mut file = tempfile::NamedTempFile::new_in(directory).map_err(storage_error)?;
        file.write_all(&self.bytes).map_err(storage_error)?;
        file.as_file().sync_all().map_err(storage_error)?;
        file.persist(path).map_err(storage_error)?;
        Ok(Installed {
            manifest: self.manifest,
            sha256,
            enabled: true,
        })
    }
}

fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn module_path(preferences: &Path, digest: &str) -> Result<PathBuf, String> {
    if !valid_digest(digest) {
        return Err("The plug-in approval has an invalid module digest.".into());
    }
    Ok(preferences
        .with_file_name("Plug-ins")
        .join(format!("{digest}.wasm")))
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let read_file = || -> std::io::Result<_> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() || metadata.len() > max as u64 {
            return Err(std::io::Error::other(format!(
                "Expected a regular file of at most {max} bytes."
            )));
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(max as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > max {
            return Err(std::io::Error::other(format!(
                "The file exceeds {max} bytes."
            )));
        }
        Ok(bytes)
    };
    read_file().map_err(|error| format!("Couldn’t read {}: {error}", path.display()))
}

fn storage_error(error: impl std::fmt::Display) -> String {
    format!("Couldn’t save the plug-in: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_endpoint_uses_https_or_http_loopback_without_url_credentials() {
        for endpoint in [
            "https://delivery.example/upload",
            "http://127.0.0.1:8765/upload",
            "http://[::1]/upload",
        ] {
            assert!(endpoint_url(endpoint).is_some(), "{endpoint}");
        }
        for endpoint in [
            "http://localhost/upload",
            "http://delivery.example/upload",
            "https://user@delivery.example/upload",
            "https:////user@delivery.example/upload",
            "https://@delivery.example/upload",
            "https://delivery.example/upload?key=123",
            "https://delivery.example/upload#first",
        ] {
            assert!(endpoint_url(endpoint).is_none(), "{endpoint}");
        }
    }
}
