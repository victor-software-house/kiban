//! Engine bridge for `kiban-duplicates` three-tier clone checks.

#[cfg(not(feature = "duplicates"))]
mod disabled;
#[cfg(feature = "duplicates")]
mod enabled;

#[cfg(not(feature = "duplicates"))]
pub use self::disabled::DuplicateRunner;
#[cfg(not(feature = "duplicates"))]
pub(super) use self::disabled::{is_duplicates_enabled, strip_duplicate_suppressions};
#[cfg(feature = "duplicates")]
pub use self::enabled::DuplicateRunner;
#[cfg(feature = "duplicates")]
pub(super) use self::enabled::{is_duplicates_enabled, strip_duplicate_suppressions};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BaselineErrors {
    Emit,
    Skip,
}
