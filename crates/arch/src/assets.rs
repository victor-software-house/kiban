//! Embedded TOML defaults for `kiban-arch`.

/// Default common callee names skipped by `arch/drift/outlier-call`.
pub(crate) const DEFAULT_IGNORE_CALLEES_TOML: &str =
    include_str!("drift/default_ignore_callees.toml");
