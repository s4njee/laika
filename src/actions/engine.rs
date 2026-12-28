//! Plan all steps against the same selection, then install catalog edits after delivery.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
};

use crate::{
    activity::Failure,
    catalog::{Catalog, Origin, Photo, PhotoId, Source},
    export::{self, Existing, ExportSettings, Item, PresetPurpose, Progress},
    imaging::Settings,
    presets::PresetStore,
    settings::Prefs,
    smart_preview::Proxies,
};

use super::{Step, Workflow};

pub(crate) struct Inputs<'a> {
    pub catalog: &'a Catalog,
    pub source: &'a Source,
    pub ids: &'a [PhotoId],
    pub prefs: &'a Prefs,
    pub develop: &'a PresetStore,
    pub export: &'a export::Presets,
    pub output: Option<&'a Path>,
}

struct Edit {
    origin: Origin,
    before_settings: Settings,
    before_keywords: Vec<String>,
    photo: Photo,
}

struct Move {
    from: Option<String>,
    to: String,
}

struct Delivery {
    settings: ExportSettings,
    items: Vec<Item>,
}

pub(crate) struct Plan {
    name: String,
    edits: Vec<Edit>,
    moves: Vec<Move>,
    deliveries: Vec<Delivery>,
}

#[derive(Default)]
pub(crate) struct Delivered {
    pub written: Vec<PathBuf>,
    pub failures: Vec<Failure>,
    pub warnings: Vec<Failure>,
    pub cancelled: bool,
}

pub(crate) struct Applied {
    pub photos: Vec<PhotoId>,
    pub collections: bool,
}

impl Plan {
    pub(crate) fn prepare(action: &Workflow, input: Inputs<'_>) -> Result<Self, String> {
        let Inputs {
            catalog,
            source,
            ids,
            prefs,
            develop,
            export,
            output,
        } = input;
        let mut unique = HashSet::new();
        let mut edits: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&id| catalog.contains(id) && unique.insert(id))
            .map(|id| {
                let photo = catalog.photo(id);
                Edit {
                    origin: photo.origin.clone(),
                    before_settings: photo.settings,
                    before_keywords: photo.keywords.clone(),
                    photo: photo.clone(),
                }
            })
            .collect();
        if edits.is_empty() {
            return Err("Choose photos before running the Action.".into());
        }
        let mut collection = match source {
            Source::Collection(id) if catalog.collection(id).is_some_and(|c| c.takes_photos()) => {
                Some(id.clone())
            }
            _ => None,
        };
        let mut moves = Vec::new();
        let mut deliveries = Vec::new();
        for step in &action.steps {
            match step {
                Step::Develop { preset } => {
                    let preset = develop.get(preset).or_else(|| {
                        let mut matches = develop.all().into_iter().filter(|option| option.name.eq_ignore_ascii_case(preset));
                        let first = matches.next()?;
                        matches.next().is_none().then_some(first)
                    }).ok_or_else(|| format!("Develop preset {preset:?} is missing or ambiguous. Choose its ID or a unique name."))?;
                    for edit in edits
                        .iter_mut()
                        .filter(|edit| edit.photo.exif.video.is_none())
                    {
                        edit.photo.settings =
                            preset.apply(&edit.photo.settings, edit.photo.as_shot);
                    }
                }
                Step::Keyword { keyword } => {
                    let word = crate::keywords::canonical_word(catalog, keyword.trim().to_owned());
                    for edit in &mut edits {
                        if !edit
                            .photo
                            .keywords
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&word))
                        {
                            edit.photo.keywords.push(word.clone());
                        }
                    }
                }
                Step::Move { collection: name } => {
                    let target = catalog.resolve_collection(name)?;
                    if !target.takes_photos() {
                        return Err(format!(
                            "{} does not accept photos by hand. Choose a regular collection.",
                            target.name
                        ));
                    }
                    if collection.as_deref() != Some(&target.id) {
                        let from = collection.replace(target.id.clone());
                        moves.push(Move {
                            from,
                            to: target.id.clone(),
                        });
                    }
                }
                Step::Export { preset, folder } => {
                    let mut settings = PresetPurpose::Export
                        .named(Some(preset), export)
                        .ok_or_else(|| format!("Export preset {preset:?} is unavailable."))?
                        .settings;
                    settings.video_preset.get_or_insert_with(|| crate::video::default_preset(prefs));
                    if let Some(path) = output.or(folder.as_deref()) {
                        settings.folder = path.to_owned();
                        settings.subfolder.clear();
                    }
                    let items: Vec<_> = edits
                        .iter()
                        .map(|edit| Item::with_catalog_photo(catalog, &edit.photo, prefs))
                        .collect();
                    if settings.existing == Existing::Overwrite {
                        export::protect_originals(&settings, &items)?;
                    }
                    deliveries.push(Delivery { settings, items });
                }
            }
        }
        Ok(Self {
            name: action.name.clone(),
            edits,
            moves,
            deliveries,
        })
    }

    pub(crate) fn count(&self) -> usize {
        self.edits.len()
    }

    pub(crate) fn photo_ids(&self) -> Vec<PhotoId> {
        self.edits.iter().map(|edit| edit.photo.id).collect()
    }

    pub(crate) fn deliver(&self, proxies: Option<&Proxies>, progress: &Progress) -> Delivered {
        let total = self
            .deliveries
            .iter()
            .map(|job| job.items.len())
            .sum::<usize>();
        progress.total.store(total + 1, Relaxed);
        let mut delivered = Delivered::default();
        let mut completed = 0;
        for job in &self.deliveries {
            if progress.cancelled() {
                break;
            }
            let report = export::run_checked(
                &job.settings,
                &job.items,
                &progress.cancel,
                proxies,
                |done, _| {
                    progress.done.store(completed + done, Relaxed);
                },
            );
            delivered.written.extend(report.written);
            delivered.failures.extend(report.failed);
            delivered.warnings.extend(report.warnings);
            completed += job.items.len();
            if !delivered.failures.is_empty() {
                break;
            }
        }
        delivered.cancelled = progress.cancelled();
        delivered
    }

    /// Check all conflicts before applying any catalog changes. Other edits and collection
    /// members are preserved while an export is running.
    pub(crate) fn apply(self, catalog: &mut Catalog) -> Result<Applied, String> {
        for edit in &self.edits {
            let desired = &edit.photo;
            if !catalog.contains(desired.id) {
                return Err(format!(
                    "{} was removed while the Action ran.",
                    desired.name
                ));
            }
            let current = catalog.photo(desired.id);
            if current.origin != edit.origin
                || (edit.before_settings != desired.settings
                    && current.settings != edit.before_settings)
                || (edit.before_keywords != desired.keywords
                    && current.keywords != edit.before_keywords)
            {
                return Err(format!("{} changed while the Action ran.", current.name));
            }
        }
        for movement in &self.moves {
            for id in movement.from.iter().chain(std::iter::once(&movement.to)) {
                if !catalog
                    .collection(id)
                    .is_some_and(|collection| collection.takes_photos())
                {
                    return Err("A collection changed while the Action ran.".into());
                }
            }
        }
        let ids = self.photo_ids();
        let mut photos = Vec::new();
        for edit in self.edits {
            let settings_changed = edit.before_settings != edit.photo.settings;
            let keywords_changed = edit.before_keywords != edit.photo.keywords;
            if settings_changed || keywords_changed {
                let photo = catalog.photo_mut(edit.photo.id);
                if settings_changed {
                    photo.settings = edit.photo.settings;
                    photo.record(
                        format!("action-{}", photo.history.len()),
                        format!("Action: {}", self.name),
                        "",
                    );
                }
                if keywords_changed {
                    photo.keywords = edit.photo.keywords;
                }
                photos.push(photo.id);
            }
        }
        let mut collections = false;
        for movement in self.moves {
            collections |= catalog.add_to_collection(&movement.to, &ids) != 0;
            if let Some(from) = movement.from {
                collections |= catalog.remove_from_collection(&from, &ids) != 0;
            }
        }
        Ok(Applied {
            photos,
            collections,
        })
    }
}
