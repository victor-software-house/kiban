//! Native Rust repository checks (`rust/toolchain`, `rust/docs`,
//! `rust/features`, `rust/versions`, and `rust/semver`).

mod commands;
mod docs;
mod toolchain;

use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::Plan;

pub use self::commands::{run_rust_features, run_rust_semver, run_rust_versions};
pub use self::docs::check_rust_docs;
pub use self::toolchain::check_rust_toolchain;
use super::{Selector, normalize_id, pack_or_selector_active, rule_selected};
use crate::files::DiscoveredFile;

const RUST_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
];

/// Rule ID for pinned Rust toolchain agreement across `mise.toml`,
/// `rust-toolchain.toml`, and `Cargo.toml`.
pub const RUST_TOOLCHAIN_RULE: &str = "rust/toolchain";
/// Rule ID for docs.rs metadata, `doc_cfg`, and pedantic/doc-lint guards.
pub const RUST_DOCS_RULE: &str = "rust/docs";
/// Rule ID for compiling advertised Cargo feature sets.
pub const RUST_FEATURES_RULE: &str = "rust/features";
/// Rule ID for manifest version checks via `verctl check versions`.
pub const RUST_VERSIONS_RULE: &str = "rust/versions";
/// Rule ID for public API compatibility via `verctl semver`.
pub const RUST_SEMVER_RULE: &str = "rust/semver";

/// Evaluates active native Rust checks (`rust/toolchain`, `rust/docs`, and
/// when explicitly selected, `rust/features`, `rust/versions`, `rust/semver`).
///
/// # Errors
///
/// Fails with [`KibanError`] when reading repository files fails.
pub fn evaluate_rust_checks(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();

    if pack_or_selector_active(plan, selectors, RUST_PACKS, "rust") {
        if rule_selected(plan, selectors, RUST_TOOLCHAIN_RULE)
            && should_run_in_process_rust_check(repo_root, selectors, RUST_TOOLCHAIN_RULE)
        {
            out.extend(check_rust_toolchain(repo_root, discovered)?);
        }
        if rule_selected(plan, selectors, RUST_DOCS_RULE)
            && should_run_in_process_rust_check(repo_root, selectors, RUST_DOCS_RULE)
        {
            out.extend(check_rust_docs(repo_root, discovered)?);
        }
    }

    if explicit_selector_match(selectors, plan, RUST_FEATURES_RULE) {
        out.extend(run_rust_features(repo_root, plan)?);
    }
    if explicit_selector_match(selectors, plan, RUST_VERSIONS_RULE) {
        out.extend(run_rust_versions(repo_root)?);
    }
    if explicit_selector_match(selectors, plan, RUST_SEMVER_RULE) {
        out.extend(run_rust_semver(repo_root)?);
    }

    Ok(out)
}

fn should_run_in_process_rust_check(
    repo_root: &Path,
    selectors: &[Selector],
    rule_id: &str,
) -> bool {
    if selectors.iter().any(|sel| sel.matches_id(rule_id)) {
        return true;
    }
    repo_root.join("Cargo.toml").is_file()
}

fn explicit_selector_match(selectors: &[Selector], plan: &Plan, rule_id: &str) -> bool {
    !selectors.is_empty()
        && selectors.iter().any(|sel| {
            let text = normalize_id(sel.as_str());
            text != "all" && !text.ends_with('*') && sel.matches_id(rule_id)
        })
        && rule_selected(plan, selectors, rule_id)
}

pub(super) fn is_fixture_manifest(rel_path: &str) -> bool {
    rel_path.contains("/tests/fixtures/")
        || rel_path.starts_with("tests/fixtures/")
        || rel_path.starts_with("testdata/")
        || rel_path.contains("/testdata/")
}
