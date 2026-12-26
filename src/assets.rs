//! Bundled fonts and icons. The stroke icons are drawn as single-colour masks and
//! tinted with the element's text colour.

use std::borrow::Cow;

use gpui_pre::{AssetSource, Result, SharedString};

#[cfg(any(target_os = "macos", target_os = "linux", target_family = "wasm"))]
pub fn load_fonts(cx: &gpui_pre::App) -> Result<()> {
    let fonts: [&'static [u8]; 5] = [
        include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
        include_bytes!("../assets/fonts/IBMPlexSans-Light.ttf"),
        include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
        include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
        include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    ];
    cx.text_system().add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
}

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($variant),* }

        impl Icon {
            pub fn path(self) -> &'static str {
                match self { $(Icon::$variant => concat!("icons/", $file, ".svg")),* }
            }
        }

        fn load_icon(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("icons/", $file, ".svg") => {
                    Some(include_bytes!(concat!("../assets/icons/", $file, ".svg")))
                })*
                _ => None,
            }
        }

        const ICON_PATHS: &[&str] = &[$(concat!("icons/", $file, ".svg")),*];
    };
}

icons! {
    Aperture => "aperture",
    MapPin => "map-pin",
    Upload => "upload",
    Download => "download",
    Plus => "plus",
    X => "x",
    Check => "check",
    Star => "star",
    StarFilled => "star-filled",
    Flag => "flag",
    FlagFilled => "flag-filled",
    FlagRejected => "flag-rejected",
    Loupe => "loupe",
    BeforeAfter => "before-after",
    Crop => "crop",
    Spot => "spot",
    Eraser => "eraser",
    Mask => "mask",
    Annotate => "annotate",
    Eye => "eye",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    ChevronLeft => "chevron-left",
    ChevronsLeft => "chevrons-left",
    ChevronsRight => "chevrons-right",
    Pipette => "pipette",
    Reset => "reset",
    Folder => "folder",
    HardDrive => "hard-drive",
    Search => "search",
    Grid => "grid",
    Gallery => "gallery",
    Timeline => "timeline",
    ViewLoupe => "view-loupe",
    ViewCompare => "view-compare",
    ViewSurvey => "view-survey",
    Sliders => "sliders",
    Target => "target",
    Lock => "lock",
    LockOpen => "lock-open",
    Reference => "reference",
    SplitRows => "split-rows",
    SplitColumns => "split-columns",
    Proof => "proof",
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(load_icon(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICON_PATHS.iter().filter(|p| p.starts_with(path)).map(|p| (*p).into()).collect())
    }
}
