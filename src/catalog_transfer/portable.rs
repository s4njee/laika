//! Interoperable files in a catalog package, staged before the package is published.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::catalog::{Catalog, PhotoId};
use crate::export::{self, ExportSettings, Item};
use crate::photo_metadata::Field;
use crate::smart_preview::Proxies;

use super::io;

pub(super) fn write(
    root: &Path,
    catalog: &Catalog,
    ids: &HashSet<PhotoId>,
    originals: &HashMap<PhotoId, PathBuf>,
    renders: bool,
    proxies: &Proxies,
) -> Result<(), String> {
    let sidecars = root.join("Sidecars");
    fs::create_dir(&sidecars).map_err(|e| io(&sidecars, e))?;
    let rendered = root.join("Rendered");
    if renders {
        fs::create_dir(&rendered).map_err(|e| io(&rendered, e))?;
    }
    let mut metadata = String::from(
        "id,name,original,copy_of,rating,label,flag,capture_time,title,caption,keywords,sidecar,jpeg",
    );
    let iptc: Vec<_> = Field::ALL
        .iter()
        .copied()
        .filter(|field| !matches!(field, Field::Title | Field::Caption))
        .collect();
    for field in &iptc {
        metadata.push(',');
        metadata.push_str(field.id());
    }
    metadata.push_str("\r\n");
    let mut photos = Vec::new();
    let settings = ExportSettings::default();
    let cancel = AtomicBool::new(false);
    for photo in catalog.photos().iter().filter(|photo| ids.contains(&photo.id)) {
        let id = photo.id;
        let original = photo.origin.path().map(|path| path.to_string_lossy());
        let bundled_path = originals.get(&photo.master_id());
        let bundled = bundled_path.map(|path| relative(root, path)).transpose()?;
        let sidecar_path = match bundled_path.filter(|_| !photo.is_virtual_copy()) {
            Some(original) => original.with_extension("xmp"),
            None => sidecars.join(format!("{id}.xmp")),
        };
        let sidecar = relative(root, &sidecar_path)?;
        let (packet, warning) = crate::metadata::portable_packet(photo);
        fs::write(&sidecar_path, packet).map_err(|e| io(&sidecar_path, e))?;
        let jpeg = if renders && photo.exif.video.is_none() {
            let path = format!("Rendered/{id}.jpg");
            let item = Item::from_catalog(catalog, id);
            let bytes = export::produce_with_proxies(&item, &settings, &cancel, Some(proxies))
                .map_err(|error| format!("Couldn't render {}. {error}", photo.name))?;
            let output = root.join(&path);
            fs::write(&output, bytes).map_err(|e| io(&output, e))?;
            Some(path)
        } else {
            None
        };
        let capture = photo.capture_time.map(|time| time.xmp_date()).unwrap_or_default();
        let flag = format!("{:?}", photo.flag);
        let keywords = serde_json::to_string(&photo.keywords).map_err(|e| e.to_string())?;
        let values = [
            id.to_string(),
            photo.name.clone(),
            original.as_deref().unwrap_or_default().into(),
            photo.copy_of.map(|id| id.to_string()).unwrap_or_default(),
            photo.rating.to_string(),
            photo.label.clone(),
            flag,
            capture,
            photo.title.clone(),
            photo.caption.clone(),
            keywords,
            sidecar.clone(),
            jpeg.clone().unwrap_or_default(),
        ];
        metadata.push_str(
            &values
                .iter()
                .map(String::as_str)
                .chain(iptc.iter().map(|&field| field.on_photo(photo)))
                .map(csv)
                .collect::<Vec<_>>()
                .join(","),
        );
        metadata.push_str("\r\n");
        photos.push(json!({
            "id": id, "name": photo.name, "original": original, "bundled_original": bundled,
            "copy_of": photo.copy_of, "sidecar": sidecar, "rendered_jpeg": jpeg, "source_xmp_warning": warning,
        }));
    }
    let csv_path = root.join("metadata.csv");
    fs::write(&csv_path, metadata).map_err(|e| io(&csv_path, e))?;
    let readme = root.join("PORTABLE.txt");
    fs::write(&readme, concat!(
        "Catalog.laika opens the complete selection in Laika.\n",
        "metadata.csv contains photo metadata and IPTC fields. Each row links to its XMP and optional JPEG.\n",
        "Bundled originals have a matching sidecar. For other originals, place the chosen XMP beside the photo and match its stem.\n",
        "Virtual copies share an original but have separate sidecars. Videos have no JPEG rendition.\n",
        "manifest.json lists relative paths, byte counts and SHA-256 checksums. VERIFY.txt checks the manifest itself.\n",
        "The catalog reconstructs Laika-specific edits and history; other editors read the XMP fields they support.\n",
    )).map_err(|e| io(&readme, e))?;

    let mut files = BTreeMap::new();
    inventory(root, root, &mut files)?;
    let path = root.join("manifest.json");
    let manifest = serde_json::to_vec_pretty(&json!({
        "version": 1, "catalog": super::PACKAGE_CATALOG, "photos": photos, "files": files,
    }))
    .map_err(|e| e.to_string())?;
    let verify = root.join("VERIFY.txt");
    fs::write(&path, &manifest).map_err(|e| io(&path, e))?;
    fs::write(&verify, format!("{:x}  manifest.json\n", Sha256::digest(&manifest)))
        .map_err(|e| io(&verify, e))
}

fn relative(root: &Path, path: &Path) -> Result<String, String> {
    let path = path.strip_prefix(root).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

fn inventory(
    root: &Path,
    folder: &Path,
    files: &mut BTreeMap<String, Value>,
) -> Result<(), String> {
    for entry in fs::read_dir(folder).map_err(|e| io(folder, e))? {
        let entry = entry.map_err(|e| io(folder, e))?;
        let path = entry.path();
        let info = entry.metadata().map_err(|e| io(&path, e))?;
        if info.is_dir() {
            inventory(root, &path, files)?;
        } else if info.is_file() {
            let mut hash = Sha256::new();
            let mut file = File::open(&path).map_err(|e| io(&path, e))?;
            let bytes = std::io::copy(&mut file, &mut hash).map_err(|e| io(&path, e))?;
            files.insert(
                relative(root, &path)?,
                json!({"bytes": bytes, "sha256": format!("{:x}", hash.finalize())}),
            );
        }
    }
    Ok(())
}

fn csv(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
