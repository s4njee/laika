//! Linear-light HDR and perspective panorama merging.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod alignment;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod render;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use render::{Frame, Options, hdr, panorama};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Projection {
    #[default]
    Perspective,
    Cylindrical,
    Spherical,
}

impl Projection {
    pub(crate) const IDS: &'static [&'static str] = &["perspective", "cylindrical", "spherical"];
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        ("perspective", "Perspective"),
        ("cylindrical", "Cylindrical"),
        ("spherical", "Spherical"),
    ];

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "perspective" => Some(Self::Perspective),
            "cylindrical" => Some(Self::Cylindrical),
            "spherical" => Some(Self::Spherical),
            _ => None,
        }
    }

    pub(crate) fn id(self) -> &'static str {
        Self::IDS[self as usize]
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn project(self, (x, y): (f32, f32), focal: f32) -> (f32, f32) {
        match self {
            Self::Perspective => (x, y),
            Self::Cylindrical => (focal * (x / focal).atan(), focal * y / focal.hypot(x)),
            Self::Spherical => (
                focal * (x / focal).atan(),
                focal * (y / focal.hypot(x)).atan(),
            ),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn unproject(self, (x, y): (f32, f32), focal: f32) -> (f32, f32) {
        match self {
            Self::Perspective => (x, y),
            Self::Cylindrical | Self::Spherical => {
                let x = focal * (x / focal).tan();
                let vertical = if self == Self::Cylindrical {
                    y / focal
                } else {
                    (y / focal).tan()
                };
                (x, vertical * focal.hypot(x))
            }
        }
    }
}
