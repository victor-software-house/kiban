//! Root `ignore` list and nested ignore stack with `!` rules and audits.

mod audit;
mod parser;
mod stack;
#[cfg(test)]
mod tests;
mod walk;

use kiban_core::{diagnostic::Diagnostic, error::KibanError, plan::IgnoreConfig};

pub use self::{
    audit::folder_for_file,
    parser::{
        INVALID_IGNORE_TAG_RULE, MISSING_IGNORE_REASON_RULE, NestedIgnoreRule, NestedRuleMeta,
        ParsedNestedIgnoreFile, UNUSED_IGNORE_RULE, parse_nested_ignore_file,
    },
    stack::{IgnoreAuditScope, IgnoreStack},
    walk::{
        DiscoveredWithSuppressions, WatchDirScan, discover_and_filter_files,
        discover_and_filter_with_suppressions, discover_watch_dirs,
    },
};

/// Checks `paths` against root `config` rules without reading nested files.
///
/// # Errors
///
/// Fails with [`KibanError::InvalidPattern`] when a glob is bad.
pub fn filter_ignored_paths(
    paths: &[String],
    config: &IgnoreConfig,
) -> Result<(Vec<bool>, Vec<Diagnostic>), KibanError> {
    if config.entries.is_empty() {
        return Ok((vec![false; paths.len()], Vec::new()));
    }
    let mut root_only = config.clone();
    root_only.nested_enabled = false;
    let stack = IgnoreStack::new(root_only, &[])?;
    let ignored_flags = paths
        .iter()
        .map(|rel_path| stack.evaluate_path_loaded(rel_path))
        .collect();
    let diagnostics = stack.audit_diagnostics(IgnoreAuditScope::Full);
    Ok((ignored_flags, diagnostics))
}
