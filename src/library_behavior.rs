//! Workflow preferences shared by the Library's inputs and other culling surfaces.

use crate::region::choices;

choices!(Advance {
    CapsLock => ("caps_lock", "With Caps Lock"),
    Always => ("always", "Always"),
    Never => ("never", "Never"),
});

impl Advance {
    pub(crate) fn enabled(self, caps_lock: bool) -> bool {
        match self {
            Self::CapsLock => caps_lock,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

choices!(OpenPhoto {
    Loupe => ("loupe", "Library Loupe"),
    Develop => ("develop", "Develop"),
});

choices!(DayBoundary {
    Midnight => ("midnight", "Midnight"),
    Four => ("four", "4:00 a.m."),
});

impl DayBoundary {
    pub(crate) fn at_four(self) -> bool {
        self == Self::Four
    }
}

choices!(DeleteConfirmation {
    Always => ("always", "Always ask"),
    AboveThreshold => ("threshold", "Ask above a photo count"),
});

impl DeleteConfirmation {
    pub(crate) fn requires_confirmation(self, count: usize, threshold: u32) -> bool {
        self == Self::Always || count > threshold as usize
    }
}

/// Bridge stores these strings as XMP labels, in red through purple order.
pub(crate) fn bridge_label_names() -> [String; 5] {
    ["Select", "Second", "Approved", "Review", "To Do"].map(str::to_owned)
}
