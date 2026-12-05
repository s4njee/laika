//! What the place Laika runs in can do. On the Mac that is everything. In a browser page
//! (webasm/plan.md) there are no files, no other programs and no Photos library, and the
//! catalog lives in memory. The interface asks here before it offers something: what can't
//! work is left out of the layout, and its shortcut does nothing.

/// Whether the app is a page in a browser.
const PAGE: bool = cfg!(target_family = "wasm");

/// There is a file system: folders and disks, photos imported from and exported to files, the
/// Trash, XMP in and beside files, smart previews beside the catalog, presets and profiles
/// read from and written to files.
pub const FILES: bool = !PAGE;

/// Photos are handed to the app by whoever is using it, picked or dropped, as their bytes
/// (`crate::handed`): how they come where there is no disk to import them from.
pub const HANDS_FILES: bool = PAGE;

/// A finished file is handed to whoever is using the app, to save where they like, one file
/// at a time and only if they agree (`page::save`): how an export leaves a page.
pub const HANDS_BACK_FILES: bool = PAGE;

/// Other programs can be started: Finder, an external editor, System Settings.
pub const PROGRAMS: bool = !PAGE;

/// An Apple Photos library can be there to import from.
pub const PHOTOS_LIBRARY: bool = cfg!(target_os = "macos");

/// The system can find things in a photo: its subject, its background, the people in it, and
/// how far away each part of it was. (The sky, and an object pointed at, are found by
/// Laika itself, anywhere.)
pub const FINDS_IN_PHOTOS: bool = !PAGE;

/// Catalogs are files: there is another to make, open or go back to, and one can be backed up
/// and restored.
pub const CATALOG_FILES: bool = !PAGE;
