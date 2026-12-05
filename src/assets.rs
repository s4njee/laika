//! Bundled icons. They are the stroke icons from the design, drawn as single-colour masks and
//! tinted with the element's text colour.

use std::borrow::Cow;

use gpui_pre::{AssetSource, Result, SharedString};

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
    Mask => "mask",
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
