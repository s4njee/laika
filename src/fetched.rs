//! Photos brought in from where the app can't read them the moment it wants them.
//!
//! A page reaches the Photos library it follows through the browser, which answers later,
//! never at once, while everything that develops a photo asks for its pixels there and then
//! (`catalog::load_source`). So a photo's pixels are fetched ahead of the asking and held
//! here, decoded, for `load_source` to find. Only the few photos last worked on are held:
//! the library is right there to fetch any other from again.

use std::sync::{Arc, Mutex};

use crate::catalog::Origin;
use crate::imaging::{SourceImage, proxy};

/// How many photos are held. A RAW's pixels at [`crate::smart_preview::EDGE`] are some 60 MB.
const HELD: usize = 4;

/// What a held photo's pixels were made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum From {
    /// A smaller picture someone else made of it (Photos' own preview).
    Preview,
    /// The original.
    Original,
}

struct Held {
    key: String,
    from: From,
    source: Arc<SourceImage>,
}

/// The photos held, the one last put or asked for at the end.
static HOLD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

fn with<T>(f: impl FnOnce(&mut Vec<Held>) -> T) -> T {
    f(&mut HOLD.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Hold `source` as `origin`'s pixels, in place of any held for it. The photo held longest
/// without being asked for makes room.
pub fn put(origin: &Origin, from: From, source: SourceImage) {
    let Some(key) = crate::smart_preview::key(origin) else { return };
    with(|hold| {
        hold.retain(|held| held.key != key);
        hold.push(Held { key, from, source: Arc::new(source) });
        if hold.len() > HELD {
            hold.remove(0);
        }
    });
}

/// What `origin`'s held pixels were made from, if any are held.
pub fn from(origin: &Origin) -> Option<From> {
    let key = crate::smart_preview::key(origin)?;
    with(|hold| hold.iter().find(|held| held.key == key).map(|held| held.from))
}

/// `origin`'s held pixels, their long side at most `max_edge`.
pub fn get(origin: &Origin, max_edge: Option<u32>) -> Option<SourceImage> {
    let key = crate::smart_preview::key(origin)?;
    let source = with(|hold| {
        let at = hold.iter().position(|held| held.key == key)?;
        let held = hold.remove(at);
        let source = held.source.clone();
        hold.push(held);
        Some(source)
    })?;
    let source = (*source).clone();
    Some(match max_edge {
        Some(edge) => proxy::fit(source, edge),
        None => source,
    })
}

/// Let go of everything held: another catalog was opened.
pub fn clear() {
    with(Vec::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(name: &str) -> Origin {
        Origin::ApplePhotos { uuid: name.into(), path: format!("/Photos Library.photoslibrary/originals/A/{name}.nef").into() }
    }

    fn picture(width: u32) -> SourceImage {
        SourceImage::from_dynamic(&image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(width, width / 2, image::Rgb([90, 120, 150]))), width)
    }

    /// A photo's pixels are held until enough others have come since, the one asked for
    /// last going last; an original takes its preview's place; and they are given no
    /// larger than was asked.
    #[test]
    fn the_last_few_photos_are_held() {
        clear();
        assert!(get(&photo("held-a"), None).is_none() && from(&photo("held-a")).is_none());
        put(&photo("held-a"), From::Preview, picture(400));
        assert_eq!(from(&photo("held-a")), Some(From::Preview));
        put(&photo("held-a"), From::Original, picture(800));
        assert_eq!(from(&photo("held-a")), Some(From::Original));
        assert_eq!(get(&photo("held-a"), None).map(|source| source.width), Some(800));
        assert_eq!(get(&photo("held-a"), Some(200)).map(|source| (source.width, source.height)), Some((200, 100)));

        for name in ["held-b", "held-c", "held-d"] {
            put(&photo(name), From::Preview, picture(100));
        }
        // Asked for again, the first is the newest: the next one to come pushes out the second.
        assert!(get(&photo("held-a"), None).is_some());
        put(&photo("held-e"), From::Preview, picture(100));
        assert!(from(&photo("held-a")).is_some() && from(&photo("held-b")).is_none());
        // A sample photo has nothing to be fetched from.
        put(&Origin::Sample(0), From::Original, picture(100));
        assert!(get(&Origin::Sample(0), None).is_none());
        clear();
    }
}
