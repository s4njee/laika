use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use serde_json::json;

use crate::{
    catalog::{Origin, Source},
    db::{CatalogMeta, WriteBatch},
    export::{self, Existing, Item, PresetPurpose},
    imaging::{color::DEFAULT_WHITE, encode::CatalogFields},
    importer::{self, ImportEdits},
    ingest::{self, Known, Mode, Plan, ScanOptions},
    presets::{self, PresetStore},
    settings::{self, Prefs},
};

use super::{Args, Error, Output, Result, Session};

pub(super) fn export(args: Args<'_>, defaults: &Prefs) -> Result<Output> {
    let preset_name = args
        .text("--preset")?
        .ok_or_else(|| Error::Usage("Choose an export preset with --preset NAME.".into()))?;
    let collection = args.text("--collection")?;
    let catalog = args.path("--catalog");
    let standalone = !args.positional.is_empty();
    if standalone && (catalog.is_some() || collection.is_some()) {
        return Err(Error::Usage(
            "Give either input files or a catalog selection.".into(),
        ));
    }
    let presets_file = export::Presets::load(&export::presets_path());
    let preset = PresetPurpose::Export
        .named(Some(preset_name), &presets_file)
        .ok_or_else(|| {
            let names: Vec<_> = presets_file
                .all()
                .into_iter()
                .filter(|preset| PresetPurpose::Export.accepts(preset))
                .map(|preset| preset.name)
                .collect();
            Error::Usage(format!(
                "Unknown or unavailable export preset {preset_name:?}. Available presets: {}.",
                names.join(", ")
            ))
        })?;
    let mut render = preset.settings.offered();
    if let Some(preset) = args.text("--video-preset")? {
        render.video_preset = Some(crate::video::Preset::from_id(preset).ok_or_else(|| {
            Error::Usage(format!("Unknown video preset {preset:?}. Use {}.", crate::video::Preset::IDS.join(", ")))
        })?);
    }
    render.video_preset.get_or_insert_with(|| crate::video::default_preset(defaults));
    if let Some(output) = args.path("--output") {
        render.folder = absolute(output)?;
        render.subfolder.clear();
    }

    // Keep the catalog session and its lock alive until all workers exit.
    let mut session = if standalone {
        None
    } else {
        Some(Session::open(catalog, defaults)?)
    };
    let _develop = PresetStore::load(&presets::presets_path());
    let source = match (session.as_ref(), collection) {
        (Some(session), Some(name)) => {
            Source::Collection(session.catalog.resolve_collection(name)?.id.clone())
        }
        _ => Source::All,
    };
    let items = if let Some(session) = &session {
        let matches = session.catalog.matcher(&source);
        session
            .catalog
            .photos()
            .iter()
            .filter(|photo| matches(photo))
            .map(|photo| Item::with_preferences(&session.catalog, photo.id, &session.prefs))
            .collect::<Vec<_>>()
    } else {
        let mut seen = HashSet::new();
        let paths = args
            .positional
            .iter()
            .map(|path| canonical(Path::new(path)))
            .collect::<Result<Vec<_>>>()?;
        paths
            .into_iter()
            .filter(|path| seen.insert(path.clone()))
            .map(|path| external_item(path, defaults))
            .collect::<Result<Vec<_>>>()?
    };
    if render.existing == Existing::Overwrite {
        export::protect_originals(&render, &items)?;
    }
    eprintln!("Exporting {} files with {preset_name}…", items.len());
    let progress = export::Progress::default();
    let proxies = session.as_ref().map(Session::proxies);
    let report = export::run_checked(
        &render,
        &items,
        &progress.cancel,
        proxies.as_ref(),
        |done, total| progress_line("Export", done, total),
    );
    for failure in &report.failed {
        if let Some(id) = failure.photo {
            eprintln!("{} (photo {id}): {}", failure.subject, failure.reason);
        } else {
            eprintln!("{}: {}", failure.subject, failure.reason);
        }
    }
    for warning in &report.warnings {
        if let Some(id) = warning.photo {
            eprintln!("{} (photo {id}): {}", warning.subject, warning.reason);
        } else {
            eprintln!("{}: {}", warning.subject, warning.reason);
        }
    }
    eprintln!(
        "Exported {}, skipped {}, failed {}.",
        report.written.len(),
        report.skipped,
        report.failed.len()
    );
    let mut output = Output {
        value: json!({
            "written": report.written.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "skipped": report.skipped, "skipped_video": 0, "failed": report.failed.len(),
            "from_smart_previews": report.from_smart_previews,
            "warnings": report.warnings.iter().map(|warning| json!({
                "photo": warning.photo, "name": warning.subject, "reason": warning.reason
            })).collect::<Vec<_>>(),
            "failures": report.failed.iter().map(|failure| json!({
                "photo": failure.photo, "name": failure.subject, "reason": failure.reason
            })).collect::<Vec<_>>(),
        }),
        partial: !report.failed.is_empty() || report.cancelled,
    };
    if !report.cancelled
        && let Some(session) = &mut session
    {
        output.partial |= super::actions::trigger(
            session,
            crate::actions::Trigger::Export,
            &source,
            &report.written_photos,
            &mut output.value,
        );
    }
    Ok(output)
}

fn external_item(path: PathBuf, prefs: &Prefs) -> Result<Item> {
    let info = ingest::probe(&path).ok_or_else(|| {
        format!(
            "Couldn’t read {} as a supported media file.",
            path.display()
        )
    })?;
    let mut fields = CatalogFields::default();
    let mut edit = Default::default();
    if let Some(xmp) = info.xmp {
        edit = xmp.settings;
        fields.title = xmp.title;
        fields.caption = xmp.caption;
        fields.keywords = xmp.keywords;
        fields.rating = xmp.rating;
        fields.location = xmp.location;
        fields.details = xmp.details;
    }
    let name = path
        .file_name()
        .expect("canonical media file has a name")
        .to_string_lossy()
        .into_owned();
    Ok(Item {
        photo: None,
        sequence_offset: None,
        name,
        origin: Origin::File { path },
        settings: edit,
        white: info.as_shot.unwrap_or(DEFAULT_WHITE),
        capture_date: info
            .capture_time
            .map(crate::capture_time::CaptureTime::date),
        date_order: prefs.region().order,
        private_location: false,
        clip: info.exif.video.map(|video| (video, Default::default())),
        fields,
    })
}

pub(super) fn import(args: Args<'_>, defaults: &Prefs) -> Result<Output> {
    if args.positional.is_empty() {
        return Err(Error::Usage(
            "Give at least one file or folder to import.".into(),
        ));
    }
    let mut session = Session::open(args.path("--catalog"), defaults)?;
    let prefs = &session.prefs;
    let paths = args
        .positional
        .iter()
        .map(|path| canonical(Path::new(path)))
        .collect::<Result<Vec<_>>>()?;
    let cancel = AtomicBool::new(false);
    let scan = ScanOptions {
        patterns: prefs
            .get(&settings::IMPORT_PATTERNS)
            .clone()
            .unwrap_or_default(),
        minimum_kb: prefs
            .value(&settings::IMPORT_MINIMUM_KB)
            .unwrap_or_default(),
        hide_folders: prefs.value(&settings::IMPORT_HIDE_FOLDERS).unwrap_or(true),
        video: prefs.value(&settings::IMPORT_INCLUDE_VIDEO).unwrap_or(true),
    };
    eprintln!("Scanning for media…");
    let candidates = ingest::scan_with(&paths, &scan, &cancel);
    if candidates.is_empty() {
        return Err(
            "No supported media matched the import inputs and scan settings."
                .to_string()
                .into(),
        );
    }
    if let Some(file) = candidates.iter().find(|file| file.path.to_str().is_none()) {
        return Err(format!(
            "The catalog requires a UTF-8 path for {}.",
            file.path.display()
        )
        .into());
    }
    let destination = args.path("--copy-to").map(absolute).transpose()?;
    if destination
        .as_ref()
        .is_some_and(|path| path.to_str().is_none())
    {
        return Err(Error::Usage("--copy-to expects a UTF-8 path.".into()));
    }
    let backup =
        if destination.is_some() && prefs.value(&settings::IMPORT_SECOND_COPY) == Some(true) {
            let path = prefs
                .get(&settings::IMPORT_SECOND_FOLDER)
                .as_ref()
                .ok_or_else(|| {
                    Error::Usage("Set a second copy destination before using Copy.".into())
                })?;
            Some(absolute(path)?)
        } else {
            None
        };
    let date_pattern = prefs
        .get(&settings::IMPORT_DATE_PATTERN)
        .clone()
        .filter(|pattern| !pattern.trim().is_empty());
    let plan = Plan {
        mode: if destination.is_some() {
            Mode::Copy
        } else {
            Mode::Add
        },
        destination,
        naming: prefs
            .get(&settings::IMPORT_NAMING)
            .clone()
            .unwrap_or(ingest::Naming::Original),
        skip_duplicates: prefs
            .value(&settings::IMPORT_SKIP_DUPLICATES)
            .unwrap_or(true),
        dated_folders: date_pattern.is_some(),
        date_pattern,
        backup,
        verify: prefs.value(&settings::IMPORT_VERIFY).unwrap_or(true),
        include_motion: scan.video,
        ..Default::default()
    };
    let known = Known::from_catalog(&session.catalog);
    let presets = PresetStore::load(&presets::presets_path());
    let mut report = ingest::run(&candidates, &plan, &known, &cancel, &|progress| {
        progress_line("Import", progress.done, progress.total);
    });
    let treatment = crate::develop_defaults::ImportDevelop::from_prefs(prefs);
    let total = report.imported.len();
    treatment.prepare_files(&mut report, &cancel, |index, _| {
        progress_line("Prepare", index, total)
    });
    let edits = ImportEdits {
        develop: prefs.get(&settings::IMPORT_DEVELOP_PRESET).clone(),
        metadata: prefs
            .get(&settings::IMPORT_METADATA_PRESET)
            .as_ref()
            .and_then(|name| prefs.get(&settings::METADATA_PRESETS).get(name))
            .cloned(),
        keywords: prefs
            .get(&settings::IMPORT_KEYWORDS)
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    let (mut photos, _) =
        importer::imported_photos(&session.catalog, prefs, &presets, &report, edits);
    let imported = photos.len();
    let ids: Vec<_> = photos.iter().map(|photo| photo.id).collect();
    if imported > 0 {
        let mut meta = CatalogMeta::of(&session.catalog);
        meta.next_batch += 1;
        if let Some(stacks) = importer::import_stacks(&session.catalog, prefs, &report, &photos) {
            meta.stacks = stacks;
        }
        let build_previews = prefs
            .value(&settings::IMPORT_SMART_PREVIEWS)
            .unwrap_or(false);
        let origins: Vec<_> = if build_previews {
            photos
                .iter()
                .filter(|photo| photo.exif.video.is_none())
                .map(|photo| photo.origin.clone())
                .collect()
        } else {
            Vec::new()
        };
        photos.extend(
            session
                .relabelled
                .iter()
                .map(|&id| session.catalog.photo(id).clone()),
        );
        if let Err(error) = session.db.write(&WriteBatch {
            photos,
            meta: Some(meta),
            ..Default::default()
        }) {
            ingest::rollback(&mut report, &plan);
            return Err(format!("Couldn’t record the import. {error}").into());
        }
        let proxies = session.proxies();
        for (index, origin) in origins.iter().enumerate() {
            progress_line("Smart previews", index, origins.len());
            if !proxies.has(origin)
                && let Err(error) = proxies.build(origin)
            {
                report.failed.push((
                    origin.path().unwrap_or(Path::new("")).to_path_buf(),
                    format!("Smart preview: {error}"),
                ));
            }
        }
    }
    for (path, error) in &report.failed {
        eprintln!("{}: {error}", path.display());
    }
    eprintln!(
        "Imported {imported}, skipped {} duplicates, {} errors.",
        report.duplicates.len(),
        report.failed.len()
    );
    let mut output = Output {
        value: json!({ "imported": imported, "ids": ids, "duplicates": report.duplicates.len(), "failed": report.failed.len() }),
        partial: !report.failed.is_empty() || report.cancelled,
    };
    if imported > 0
        && session
            .prefs
            .get(&settings::ACTION_HOOKS)
            .after_import
            .is_some()
    {
        session.catalog = session
            .db
            .load()?
            .ok_or("The catalog couldn't be read after import.".to_string())?;
        session.relabelled.clear();
        output.partial |= super::actions::trigger(
            &mut session,
            crate::actions::Trigger::Import,
            &Source::PreviousImport,
            &ids,
            &mut output.value,
        );
    }
    Ok(output)
}

fn progress_line(stage: &str, done: usize, total: usize) {
    let interval = (total / 20).max(1);
    if done == total || done.is_multiple_of(interval) {
        eprintln!("{stage} {done}/{total}");
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()).into())
}

fn canonical(path: &Path) -> Result<PathBuf> {
    path.canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()).into())
}
