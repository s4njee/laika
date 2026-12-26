//! Names and value semantics for the desktop environment overrides.

use std::{ffi::OsString, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnvSwitch {
    Gpu,
    Display,
    Editor,
    Catalog,
    Lensfun,
    Logs,
    Timing,
    TileTrace,
}

impl EnvSwitch {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Gpu => "LAIKA_GPU",
            Self::Display => "LAIKA_DISPLAY",
            Self::Editor => "LAIKA_EDITOR",
            Self::Catalog => "LAIKA_CATALOG",
            Self::Lensfun => "LAIKA_LENSFUN",
            Self::Logs => "LAIKA_LOG_DIR",
            Self::Timing => "LAIKA_TIMING",
            Self::TileTrace => "LAIKA_TRACE_TILES",
        }
    }

    pub(crate) fn value(self) -> Option<OsString> {
        std::env::var_os(self.name())
    }

    pub(crate) fn path(self) -> Option<PathBuf> {
        self.value().map(PathBuf::from)
    }
}

pub(crate) fn gpu_forced_off() -> bool {
    EnvSwitch::Gpu
        .value()
        .as_deref()
        .and_then(|value| value.to_str())
        .is_some_and(|value| matches!(value, "off" | "0" | "no"))
}

pub(crate) fn display_forced_srgb() -> bool {
    EnvSwitch::Display
        .value()
        .as_deref()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("srgb"))
}

pub(crate) fn catalog_override() -> Option<(&'static str, PathBuf)> {
    const LEGACY: &str = "SILVERPRINT_CATALOG";
    EnvSwitch::Catalog
        .path()
        .map(|path| (EnvSwitch::Catalog.name(), path))
        .or_else(|| std::env::var_os(LEGACY).map(|path| (LEGACY, PathBuf::from(path))))
}
