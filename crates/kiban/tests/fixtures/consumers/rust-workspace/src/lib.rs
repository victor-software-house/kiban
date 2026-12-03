//! Sample consumer library for release gate checks.

/// Returns a static greeting string without escaped quotes.
#[must_use]
pub const fn greeting() -> &'static str {
    r#"hello "consumer""#
}
