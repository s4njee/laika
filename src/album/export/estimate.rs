//! Sample image encodes without writing files, then account for the HTML and manifest.

use std::fs;

use super::{
    AssetData, FullSize, Progress, Request, album_document, encode_photo,
    manifest::{Entry, Manifest},
    original_to_copy, photo_stem,
};

const SAMPLES_PER_GROUP: usize = 8;

pub(in crate::album) struct Estimate {
    pub total: u64,
    pub photos: usize,
}

pub(in crate::album) fn estimate(request: &Request, progress: &Progress) -> Option<Estimate> {
    let options = &request.album.output;
    // Gallery-only images, larger JPEGs and copies of originals have different costs.
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for (index, photo) in request.photos.iter().enumerate() {
        let original_size = original_to_copy(photo, options)
            .and_then(|path| fs::metadata(path).ok())
            .map(|metadata| metadata.len());
        let group = if original_size.is_some() {
            2
        } else if photo.cell.open_full && options.full_size() != FullSize::Gallery {
            1
        } else {
            0
        };
        groups[group].push((index, original_size));
    }

    let mut estimate = Manifest::default();
    let mut image_bytes = 0;
    let mut files = Vec::new();
    for group in groups.iter().filter(|group| !group.is_empty()) {
        let sample_count = group.len().min(SAMPLES_PER_GROUP);
        for sample in 0..sample_count {
            if progress.cancelled() {
                return None;
            }
            let range =
                sample * group.len() / sample_count..(sample + 1) * group.len() / sample_count;
            let bucket = &group[range];
            // Spread the work across the album, with a second candidate if the first fails.
            let middle = (bucket.len() / 2 + sample) % bucket.len();
            let mut failed = None;
            let representative = bucket
                .iter()
                .cycle()
                .skip(middle)
                .take(bucket.len().min(2))
                .find_map(|&(index, original_size)| {
                    let photo = &request.photos[index];
                    let stem = photo_stem(options, &photo.item, index + 1);
                    let mut assets = Vec::new();
                    let mut original_name = None;
                    let images = encode_photo(
                        photo,
                        options,
                        &stem,
                        progress,
                        request.proxies.as_ref(),
                        false,
                        &mut |name, data| {
                            let bytes = match data {
                                AssetData::Encoded(bytes) => bytes.len() as u64,
                                AssetData::Original(path) => {
                                    original_name = Some(name.to_owned());
                                    match original_size {
                                        Some(bytes) => bytes,
                                        None => fs::metadata(path)?.len(),
                                    }
                                }
                            };
                            assets.push((name.to_owned(), bytes));
                            Ok(())
                        },
                    );
                    match images {
                        Ok(images) => Some((images, assets, original_name)),
                        Err(_) => {
                            failed = Some(index);
                            None
                        }
                    }
                });
            let Some((images, assets, original_name)) = representative else {
                continue;
            };
            for &(index, original_size) in bucket {
                if failed == Some(index) {
                    continue;
                }
                let assets = assets
                    .iter()
                    .map(|(name, bytes)| {
                        let bytes = if original_name.as_ref() == Some(name) {
                            original_size.unwrap_or(*bytes)
                        } else {
                            *bytes
                        };
                        files.push(name.clone());
                        image_bytes += bytes;
                        (name.clone(), bytes)
                    })
                    .collect();
                let id = request.photos[index].cell.photo;
                estimate
                    .photos
                    .insert(id, Entry::for_estimate(images.clone(), assets));
            }
        }
    }
    if progress.cancelled() || estimate.photos.is_empty() {
        return None;
    }
    let page = album_document(request, &estimate, &files);
    let manifest = serde_json::to_vec(&estimate).ok()?;
    Some(Estimate {
        total: image_bytes + page.len() as u64 + manifest.len() as u64,
        photos: estimate.photos.len(),
    })
}
