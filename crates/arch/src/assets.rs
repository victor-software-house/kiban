//! Embedded TOML defaults for `kiban-arch`.

/// Default generic stdlib/collection/conversion callees excluded from
/// `arch/drift/outlier-call` unless overridden in `.kiban/init.luau`.
pub(crate) const DEFAULT_IGNORE_CALLEES_TOML: &str =
    include_str!("drift/default_ignore_callees.toml");
