//! Image inputs and file ownership for incremental album publishing.

use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{ImageFiles, Photo};
use crate::{
    album::output::{FullSize, Settings},
    catalog::{Origin, PhotoId},
    export::Watermark,
    imaging::{
        encode::{MetadataOptions, MetadataScope},
        xmp::Xmp,
    },
    smart_preview::Proxies,
};

pub(super) const FILE: &str = ".laika-album.json";
const VERSION: u32 = 1;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Manifest {
    version: u32,
    pub photos: BTreeMap<PhotoId, Entry>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: VERSION,
            photos: BTreeMap::new(),
        }
    }
}

impl Manifest {
    pub fn read(images: &Path) -> io::Result<Option<Self>> {
        let path = images.join(FILE);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.is_file() => return Err(invalid()),
            Ok(_) => {}
        }
        let manifest: Self = serde_json::from_reader(io::BufReader::new(fs::File::open(path)?))
            .map_err(|_| invalid())?;
        let mut names = HashSet::new();
        if manifest.version != VERSION
            || !manifest.photos.values().all(|entry| {
                entry.images.dimensions.0 > 0
                    && entry.images.dimensions.1 > 0
                    && !entry.images.sources.is_empty()
                    && entry.images.sources.iter().all(|source| {
                        entry.files.contains_key(&source.primary.file)
                            && source
                                .smaller
                                .iter()
                                .all(|image| entry.files.contains_key(&image.file))
                    })
                    && entry
                        .images
                        .full_image
                        .as_ref()
                        .is_none_or(|image| entry.files.contains_key(&image.file))
                    && entry.images.social_jpeg.as_ref().is_none_or(|file| entry.files.contains_key(file))
                    && entry
                        .files
                        .keys()
                        .all(|file| stem(file).is_some() && names.insert(file.to_lowercase()))
            })
        {
            return Err(invalid());
        }
        Ok(Some(manifest))
    }

    pub fn write(&self, path: &Path) -> io::Result<u64> {
        let mut file = fs::File::create(path)?;
        serde_json::to_writer(&mut file, self).map_err(io::Error::other)?;
        file.sync_all()?;
        Ok(file.metadata()?.len())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Entry {
    inputs: String,
    pub images: ImageFiles,
    pub files: BTreeMap<String, Asset>,
}

impl Entry {
    pub fn new(
        inputs: String,
        images: ImageFiles,
        names: Vec<String>,
        dir: &Path,
    ) -> io::Result<Self> {
        let files = names
            .into_iter()
            .map(|name| {
                let sha256 = file_hash(&inputs, &name);
                let stamp = Stamp::output(&dir.join(&name))?;
                Ok((name, Asset { sha256, stamp }))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            inputs,
            images,
            files,
        })
    }

    pub fn reusable(&self, inputs: &str, dir: &Path) -> bool {
        self.inputs == inputs
            && self.files.iter().all(|(name, file)| {
                file.sha256 == file_hash(inputs, name) && file.stamp.matches(&dir.join(name))
            })
    }

    pub(super) fn for_estimate(images: ImageFiles, files: Vec<(String, u64)>) -> Self {
        // These placeholder values account for the serialized file records in the estimate.
        let files = files
            .into_iter()
            .map(|(name, bytes)| {
                let stamp = Stamp {
                    bytes,
                    device: 1_000_000,
                    inode: 1_000_000,
                    modified: (2_000_000_000, 100_000_000),
                    changed: (2_000_000_000, 100_000_000),
                };
                (
                    name,
                    Asset {
                        stamp,
                        sha256: "0".repeat(64),
                    },
                )
            })
            .collect();
        Self {
            inputs: "0".repeat(64),
            images,
            files,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Asset {
    sha256: String,
    pub stamp: Stamp,
}

/// File identity and nanosecond change times let the exporter detect modified sources and
/// retain a user's replacement for a previously generated image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub fn bytes(self) -> u64 {
        self.bytes
    }

    pub fn new(metadata: fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            bytes: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }

    pub fn output(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::other(
                "The album image is no longer a regular file",
            ));
        }
        Ok(Self::new(metadata))
    }

    fn source(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        metadata.is_file().then(|| Self::new(metadata))
    }

    pub fn matches(self, path: &Path) -> bool {
        Self::output(path).is_ok_and(|current| current == self)
    }
}

pub(super) fn stem(file: &str) -> Option<&str> {
    if file
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
    {
        return None;
    }
    let (base, extension) = file.rsplit_once('.')?;
    let (stem, size) = base.rsplit_once('-')?;
    (!stem.is_empty()
        && !extension.is_empty()
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && (matches!(size, "full" | "original" | "social")
            || (!size.is_empty() && size.bytes().all(|byte| byte.is_ascii_digit()))))
    .then_some(stem)
}

pub(super) fn output_inputs(settings: &Settings) -> Value {
    let mut output = settings.to_json();
    output
        .as_object_mut()
        .expect("album options")
        .remove("embed_fonts");
    let watermark = match &settings.export.watermark {
        Watermark::Image(path) => json!(Stamp::source(path)),
        // Rebuild renditions made with the old, platform-specific text renderer.
        Watermark::Text(_) => json!("plex-text"),
        Watermark::None => Value::Null,
    };
    json!([
        VERSION,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        output,
        watermark
    ])
}

pub(super) fn photo_inputs(
    photo: &Photo,
    settings: &Settings,
    output: &Value,
    name: &str,
    proxies: Option<&Proxies>,
) -> (String, bool) {
    let item = &photo.item;
    let scope = settings.export.metadata;
    let (source, uses_preview) = match &item.origin {
        Origin::Sample(id) => (json!(["sample", id]), false),
        origin => {
            let path = origin.path().expect("file-backed photo");
            let original = Stamp::source(path);
            let proxy = original
                .is_none()
                .then(|| {
                    proxies?
                        .path_of(origin)
                        .and_then(|path| Stamp::source(&path))
                })
                .flatten();
            let sidecar = (scope != MetadataScope::None)
                .then(|| Stamp::source(&crate::metadata::sidecar_path(path)))
                .flatten();
            (
                json!([
                    path.as_os_str().as_encoded_bytes(),
                    original,
                    proxy,
                    sidecar
                ]),
                proxy.is_some(),
            )
        }
    };
    let fields = &item.fields;
    let metadata = if scope == MetadataScope::None {
        Value::Null
    } else {
        let strip_location = settings.export.strip_location || item.private_location;
        let details = fields
            .details
            .for_export(
                &Xmp::new(),
                &MetadataOptions {
                    scope,
                    strip_location,
                    strip_personal: settings.export.strip_personal,
                },
            )
            .to_json();
        if scope == MetadataScope::CopyrightOnly {
            details
        } else {
            json!([
                details,
                fields.title,
                fields.caption,
                fields.keywords,
                fields.rating,
                fields.location.map(|location| location.to_json())
            ])
        }
    };
    let inputs = json!([
        output,
        source,
        crate::db::settings_to_json(&item.settings),
        item.white,
        name,
        item.private_location,
        metadata,
        photo.cell.open_full && settings.full_size() != FullSize::Gallery,
    ]);
    (
        format!("{:x}", Sha256::digest(inputs.to_string())),
        uses_preview,
    )
}

fn file_hash(inputs: &str, name: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(inputs);
    hash.update(name);
    format!("{:x}", hash.finalize())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The existing album manifest is unrecognized",
    )
}
