use std::{
    collections::HashSet,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{Mode, Plan, Report, sidecar_path, volume_id};

/// Check the entire card after copying, without limiting the inventory to the import filters.
pub(crate) fn check_card(
    root: &Path,
    plan: &Plan,
    report: &Report,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if plan.mode == Mode::Add {
        return Err("The catalog references files on the card.".into());
    }
    if !plan.verifies_copies() {
        return Err("Copy verification was off for this import.".into());
    }
    if !report.failed.is_empty() {
        return Err("Some files failed to import. Review the failures.".into());
    }
    if !report.duplicates.is_empty() {
        return Err("Skipped duplicates weren’t verified off the card.".into());
    }
    if report.imported.is_empty() {
        return Err("No copies were verified in this import.".into());
    }

    let mut copied = HashSet::new();
    let card_volume =
        volume_id(root).map_err(|error| format!("Couldn’t read the card ({error})."))?;
    for file in &report.imported {
        copied.insert(file.source.as_path());
        if let Some(sidecar) = &file.sidecar {
            copied.insert(sidecar);
        }
    }
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in
            fs::read_dir(directory).map_err(|error| format!("Couldn’t list the card ({error})."))?
        {
            if cancel.load(Ordering::Relaxed) {
                return Err("The card check was cancelled.".into());
            }
            let entry = entry.map_err(|error| format!("Couldn’t list the card ({error})."))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|error| format!("Couldn’t read the card ({error})."))?;
            if kind.is_dir() && volume_id(&path).ok() == Some(card_volume) {
                directories.push(path);
            } else if !kind.is_file() || !copied.remove(path.as_path()) {
                let label = path.strip_prefix(root).unwrap_or(&path).display();
                return Err(format!(
                    "“{label}” on the card has no verified copy from this import."
                ));
            }
        }
    }
    if !copied.is_empty() {
        return Err("Some files disappeared from the card during import.".into());
    }

    if plan.backup.is_some() && report.backups.len() != report.imported.len() {
        return Err("Some second copies couldn’t be verified.".into());
    }
    let off_card = |path: &Path| {
        fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
            && volume_id(path).is_ok_and(|id| id != card_volume)
    };
    if report.imported.iter().any(|file| {
        !off_card(&file.path) || (file.sidecar.is_some() && !off_card(&sidecar_path(&file.path)))
    }) {
        return Err("Some primary copies are on the card or are unavailable.".into());
    }
    if report
        .backups
        .iter()
        .any(|(path, sidecar)| !off_card(path) || (*sidecar && !off_card(&sidecar_path(path))))
    {
        return Err("Some second copies are on the card or are unavailable.".into());
    }
    Ok(())
}
