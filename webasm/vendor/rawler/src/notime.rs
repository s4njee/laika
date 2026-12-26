//! Added for Silverprint's browser build (webasm/scripts/vendor-rawler.sh): a clock that
//! does nothing, in place of `std::time::Instant` where the crate times its own work.

pub struct Instant;

impl Instant {
    pub fn now() -> Self {
        Instant
    }

    pub fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}
