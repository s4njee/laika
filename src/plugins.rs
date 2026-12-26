//! Shared plug-in execution for the desktop and headless commands.

mod package;
mod workspace;

pub(crate) use package::{Installed, Package, Permission, Registry};

use std::{collections::HashSet, path::Path, sync::atomic::Ordering::Relaxed};

use laika_plugin::Guest;
use serde::Deserialize;
use serde_json::json;

use crate::{
    catalog::{Catalog, Origin, PhotoId},
    export::{self, Item, Progress},
    imaging::{encode::MetadataScope, output::Resize},
    network::Network,
    settings::{PLUGINS, Prefs},
    smart_preview::Proxies,
};

pub(crate) struct Job {
    grant: Installed,
    photos: Vec<Input>,
}

struct Input {
    id: PhotoId,
    origin: Origin,
    name: String,
    rating: u8,
    keywords: Vec<String>,
    field: Option<(String, String)>,
    image: Option<Item>,
}

enum Effect {
    Field(Option<String>),
    Catalog(CatalogChange),
    Upload(bool),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldChange {
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogChange {
    rating: Option<u8>,
    #[serde(default)]
    add_keywords: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    upload: bool,
}

#[derive(Default)]
pub(crate) struct Run {
    pub uploaded: usize,
    pub error: Option<String>,
    effects: Vec<Effect>,
}

impl Job {
    pub(crate) fn prepare(
        grant: Installed,
        catalog: &Catalog,
        ids: &[PhotoId],
        prefs: &Prefs,
    ) -> Result<Self, String> {
        if !grant.enabled {
            return Err("This plug-in’s permission has been revoked.".into());
        }
        let mut seen = HashSet::new();
        let photos = ids
            .iter()
            .copied()
            .filter(|&id| catalog.contains(id) && seen.insert(id))
            .map(|id| {
                let photo = catalog.photo(id);
                Input {
                    id,
                    origin: photo.origin.clone(),
                    name: photo.name.clone(),
                    rating: photo.rating,
                    keywords: photo.keywords.clone(),
                    field: photo.plugin_fields.get(&grant.manifest.id).cloned(),
                    image: (photo.exif.video.is_none()
                        && matches!(grant.manifest.permission, Permission::Export { .. }))
                    .then(|| Item::with_preferences(catalog, id, prefs)),
                }
            })
            .collect::<Vec<_>>();
        if photos.is_empty() {
            return Err("Choose photos before running the plug-in.".into());
        }
        Ok(Self { grant, photos })
    }

    pub(crate) fn ids(&self) -> Vec<PhotoId> {
        self.photos.iter().map(|photo| photo.id).collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.photos.len()
    }

    pub(crate) fn approved(&self, prefs: &Prefs) -> bool {
        prefs.get(&PLUGINS).get(&self.grant.manifest.id) == Some(&self.grant)
    }

    pub(crate) fn run(
        &self,
        path: &Path,
        network: &Network,
        proxies: &Proxies,
        progress: &Progress,
    ) -> Run {
        let mut result = Run::default();
        result.error = self
            .execute(path, network, proxies, progress, &mut result)
            .err();
        result
    }

    fn execute(
        &self,
        path: &Path,
        network: &Network,
        proxies: &Proxies,
        progress: &Progress,
        result: &mut Run,
    ) -> Result<(), String> {
        progress.total.store(self.len() + 1, Relaxed);
        let is_export = matches!(self.grant.manifest.permission, Permission::Export { .. });
        if is_export {
            network
                .check_plugin_upload(&self.grant, &progress.cancel)
                .map_err(|e| e.to_string())?;
        }
        if network.preferences_path().is_some() && !self.approved(&Prefs::load(path)) {
            return Err(
                "The plug-in’s approval changed. Review its permissions in Settings.".into(),
            );
        }
        let guest = self.grant.guest(path)?;
        let mut jpeg = export::ExportSettings::default();
        jpeg.file_type = export::FileType::Jpeg;
        jpeg.quality = 85;
        jpeg.resize = Some(Resize::LongEdge(2048));
        jpeg.dont_enlarge = true;
        jpeg.metadata = MetadataScope::None;
        jpeg.strip_location = true;
        jpeg.strip_personal = true;
        for photo in &self.photos {
            if progress.cancelled() {
                return Err("The plug-in run was cancelled.".into());
            }
            let work = || -> Result<Effect, String> {
                let effect = self.effect(&guest, photo)?;
                if matches!(effect, Effect::Upload(true)) {
                    let item = photo
                        .image
                        .as_ref()
                        .ok_or("Plug-in uploads support still photos.")?;
                    network
                        .check_plugin_upload(&self.grant, &progress.cancel)
                        .map_err(|e| e.to_string())?;
                    let bytes =
                        export::produce_with_proxies(item, &jpeg, &progress.cancel, Some(proxies))?;
                    network
                        .upload_plugin_jpeg(&self.grant, &bytes, &progress.cancel)
                        .map_err(|e| e.to_string())?;
                }
                Ok(effect)
            };
            let effect = work().map_err(|error| format!("{}: {error}", photo.name))?;
            result.uploaded += usize::from(matches!(effect, Effect::Upload(true)));
            result.effects.push(effect);
            progress.done.fetch_add(1, Relaxed);
        }
        Ok(())
    }

    fn effect(&self, guest: &Guest, photo: &Input) -> Result<Effect, String> {
        let input = json!({
            "api": 1,
            "photo": { "name": photo.name, "rating": photo.rating, "keywords": photo.keywords },
        });
        let output = guest.call(input.to_string().as_bytes())?;
        let invalid = |error| format!("Invalid plug-in response: {error}");
        match &self.grant.manifest.permission {
            Permission::Metadata { .. } => {
                let response: FieldChange = serde_json::from_slice(&output).map_err(invalid)?;
                if !response.value.is_empty() && !package::valid_text(&response.value, 4096) {
                    return Err("The custom field must be at most 4096 bytes of plain text.".into());
                }
                Ok(Effect::Field(
                    (!response.value.is_empty()).then_some(response.value),
                ))
            }
            Permission::Catalog => {
                let change: CatalogChange = serde_json::from_slice(&output).map_err(invalid)?;
                if change.rating.is_some_and(|rating| rating > 5)
                    || change.add_keywords.len() > 32
                    || change
                        .add_keywords
                        .iter()
                        .any(|word| !package::valid_text(word, 256))
                {
                    return Err("Expected a rating from 0 to 5 and at most 32 keywords of 1–256 bytes each.".into());
                }
                Ok(Effect::Catalog(change))
            }
            Permission::Export { .. } => {
                let response: Upload = serde_json::from_slice(&output).map_err(invalid)?;
                Ok(Effect::Upload(response.upload))
            }
        }
    }

    /// Check every input before making any catalog change.
    pub(crate) fn apply(self, run: Run, catalog: &mut Catalog) -> Result<Vec<PhotoId>, String> {
        if let Some(error) = run.error {
            return Err(error);
        }
        if matches!(self.grant.manifest.permission, Permission::Export { .. }) {
            return Ok(Vec::new());
        }
        let id = &self.grant.manifest.id;
        for input in &self.photos {
            if !catalog.contains(input.id) {
                return Err(format!("{} was removed while the plug-in ran.", input.name));
            }
            let photo = catalog.photo(input.id);
            if photo.origin != input.origin
                || photo.name != input.name
                || photo.rating != input.rating
                || photo.keywords != input.keywords
                || matches!(self.grant.manifest.permission, Permission::Metadata { .. })
                    && photo.plugin_fields.get(id) != input.field.as_ref()
            {
                return Err(format!(
                    "{} changed while the plug-in ran. Run it again on the updated photo.",
                    input.name
                ));
            }
        }
        let mut changed = Vec::new();
        for (input, effect) in self.photos.into_iter().zip(run.effects) {
            match (&self.grant.manifest.permission, effect) {
                (Permission::Metadata { field }, Effect::Field(value)) => {
                    let value = value.map(|value| (field.clone(), value));
                    if value == input.field {
                        continue;
                    }
                    let fields = &mut catalog.photo_mut(input.id).plugin_fields;
                    match value {
                        Some(value) => {
                            fields.insert(id.clone(), value);
                        }
                        None => {
                            fields.remove(id);
                        }
                    }
                }
                (Permission::Catalog, Effect::Catalog(change)) => {
                    let mut words = input.keywords.clone();
                    for word in change.add_keywords {
                        let word = crate::keywords::canonical_word(catalog, word);
                        if !words
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&word))
                        {
                            words.push(word);
                        }
                    }
                    let rating = change.rating.unwrap_or(input.rating);
                    if words == input.keywords && rating == input.rating {
                        continue;
                    }
                    let photo = catalog.photo_mut(input.id);
                    photo.rating = rating;
                    photo.keywords = words;
                }
                _ => {
                    unreachable!("guest responses are decoded according to the approved permission")
                }
            }
            changed.push(input.id);
        }
        Ok(changed)
    }
}
