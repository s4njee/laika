//! Platform capabilities used by the app and the download tables.
//! A browser page (webasm/plan.md) handles photo bytes and keeps its catalog in memory.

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

#[allow(dead_code)] // The release notes describe all three platforms on any build host.
#[derive(Clone, Copy)]
pub enum DesktopPlatform {
    MacOs,
    Linux,
    Windows,
}

#[derive(Clone, Copy)]
pub enum RawDecoder {
    CoreImage,
    FlashRaw,
}

/// Keep these in step with the platform implementations as features become available.
#[allow(dead_code)] // The release notes also read capabilities that are gated by cfg in the app.
pub struct DesktopCapabilities {
    pub raw: Option<RawDecoder>,
    pub heic: bool,
    pub apple_photos: bool,
    pub xmp: bool,
    pub trash: bool,
    pub vision_masks: bool,
    pub display_profiles: bool,
    pub text_watermarks: bool,
    pub camera_cards: bool,
}

// The two published v0.2.0 releases carry the same executable archives.
// Keep their capabilities pinned when newer builds gain features.
pub const fn v02_download_capabilities(platform: DesktopPlatform) -> DesktopCapabilities {
    match platform {
        DesktopPlatform::MacOs => DesktopCapabilities {
            raw: Some(RawDecoder::CoreImage),
            heic: true,
            apple_photos: true,
            xmp: true,
            trash: true,
            vision_masks: true,
            display_profiles: true,
            text_watermarks: true,
            camera_cards: true,
        },
        DesktopPlatform::Linux | DesktopPlatform::Windows => DesktopCapabilities {
            raw: None,
            heic: false,
            apple_photos: false,
            xmp: false,
            trash: false,
            vision_masks: false,
            display_profiles: false,
            text_watermarks: false,
            camera_cards: false,
        },
    }
}

pub const fn desktop_capabilities(platform: DesktopPlatform) -> DesktopCapabilities {
    match platform {
        DesktopPlatform::MacOs => v02_download_capabilities(platform),
        DesktopPlatform::Linux => DesktopCapabilities {
            raw: Some(RawDecoder::FlashRaw),
            camera_cards: true,
            xmp: true,
            text_watermarks: true,
            trash: true,
            ..v02_download_capabilities(platform)
        },
        DesktopPlatform::Windows => DesktopCapabilities {
            raw: Some(RawDecoder::FlashRaw),
            text_watermarks: true,
            ..v02_download_capabilities(platform)
        },
    }
}

#[cfg(target_os = "macos")]
const DESKTOP_PLATFORM: DesktopPlatform = DesktopPlatform::MacOs;
#[cfg(target_os = "linux")]
const DESKTOP_PLATFORM: DesktopPlatform = DesktopPlatform::Linux;
#[cfg(target_os = "windows")]
const DESKTOP_PLATFORM: DesktopPlatform = DesktopPlatform::Windows;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub const RAW_DECODER: Option<RawDecoder> = desktop_capabilities(DESKTOP_PLATFORM).raw;

/// An Apple Photos library can be there to import from.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub const PHOTOS_LIBRARY: bool = desktop_capabilities(DESKTOP_PLATFORM).apple_photos;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub const PHOTOS_LIBRARY: bool = false;

/// The system can find things in a photo: its subject, its background, the people in it, and
/// how far away each part of it was. (The sky, and an object pointed at, are found by
/// Laika itself, anywhere.)
pub const FINDS_IN_PHOTOS: bool = !PAGE;

/// Catalogs are files: there is another to make, open or go back to, and one can be backed up
/// and restored.
pub const CATALOG_FILES: bool = !PAGE;

/// Platform names shared by the settings registry and its consumers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    MacOs,
    Linux,
    Windows,
    Browser,
}

impl Platform {
    pub(crate) const DESKTOP: &'static [Self] = &[Self::MacOs, Self::Linux, Self::Windows];
    pub(crate) const MAC: &'static [Self] = &[Self::MacOs];
    pub(crate) const MAC_LINUX: &'static [Self] = &[Self::MacOs, Self::Linux];
    pub(crate) const ALL: &'static [Self] = &[Self::MacOs, Self::Linux, Self::Windows, Self::Browser];
    pub(crate) const CURRENT: Option<Self> = if cfg!(target_os = "macos") {
        Some(Self::MacOs)
    } else if cfg!(target_os = "linux") {
        Some(Self::Linux)
    } else if cfg!(target_os = "windows") {
        Some(Self::Windows)
    } else if PAGE {
        Some(Self::Browser)
    } else {
        None
    };
}
