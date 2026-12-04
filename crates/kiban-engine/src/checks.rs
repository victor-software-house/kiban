//! Native repository policy, budget, commit, and Rust toolchain checks.

pub mod commit_msg;
pub mod mise_layout;
pub mod rust_checks;
pub mod specs;
pub mod workflow;

use std::collections::BTreeSet;
use std::path::Path;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use serde::de::DeserializeOwned;

use crate::files::DiscoveredFile;

/// Normalized rule or check selector parsed from CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    raw: String,
    normalized: String,
}

impl Selector {
    /// Parses one CLI selector such as `workflow/*`, `rust:structure`, or
    /// `specs:budget`.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let normalized = normalize_id(trimmed);
        Self {
            raw: trimmed.to_owned(),
            normalized,
        }
    }

    /// Returns the original selector text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Returns true when `rule_id` matches this selector.
    #[must_use]
    pub fn matches_id(&self, rule_id: &str) -> bool {
        let candidate = normalize_id(rule_id);
        if self.normalized == "all" || self.normalized == "*" {
            return true;
        }
        if let Some(prefix) = self.normalized.strip_suffix("/*") {
            return candidate == prefix
                || candidate
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'));
        }
        if let Some(prefix) = self.normalized.strip_suffix('*') {
            return candidate.starts_with(prefix);
        }
        candidate == self.normalized
    }

    /// Returns true when any rule starting with `namespace/` could match.
    #[must_use]
    pub fn matches_namespace(&self, namespace: &str) -> bool {
        let ns = normalize_id(namespace);
        if self.normalized == "all" || self.normalized == "*" {
            return true;
        }
        if let Some(prefix) = self.normalized.strip_suffix("/*") {
            return prefix == ns;
        }
        if let Some(prefix) = self.normalized.strip_suffix('*') {
            return ns.starts_with(prefix) || prefix.starts_with(&format!("{ns}/"));
        }
        self.normalized == ns
            || self
                .normalized
                .strip_prefix(&ns)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Normalizes colon aliases (`rust:structure`, `specs:budget`) to slash IDs.
#[must_use]
pub fn normalize_id(id: &str) -> String {
    if let Some((prefix, rest)) = id.split_once(':') {
        format!("{prefix}/{rest}")
    } else {
        id.to_owned()
    }
}

/// Returns true when `rule_id` is neither disabled in `plan` nor excluded by
/// `selectors`.
#[must_use]
pub fn rule_selected(plan: &Plan, selectors: &[Selector], rule_id: &str) -> bool {
    if is_disabled(plan, rule_id) {
        return false;
    }
    if selectors.is_empty() {
        return true;
    }
    selectors.iter().any(|sel| sel.matches_id(rule_id))
}

/// Returns true when `rule_id` (or its colon alias) is listed in
/// `plan.disabled`.
#[must_use]
pub fn is_disabled(plan: &Plan, rule_id: &str) -> bool {
    if plan.disabled.contains(rule_id) {
        return true;
    }
    if let Some((ns, name)) = rule_id.split_once('/') {
        let colon = format!("{ns}:{name}");
        if plan.disabled.contains(&colon) {
            return true;
        }
    }
    false
}

/// Returns true when any pack in `names` is enabled in `plan`, or when
/// `selectors` explicitly targets `namespace`.
#[must_use]
pub fn pack_or_selector_active(
    plan: &Plan,
    selectors: &[Selector],
    pack_names: &[&str],
    namespace: &str,
) -> bool {
    if !selectors.is_empty() {
        return selectors.iter().any(|sel| sel.matches_namespace(namespace));
    }
    plan.packs
        .iter()
        .any(|pack| pack_names.contains(&pack.as_str()))
}

/// Builds a 1-indexed line span for `line_num` within `source`.
#[must_use]
pub fn line_span(source: &str, line_num: usize) -> Span {
    let target = line_num.max(1);
    let mut byte_start = 0usize;

    for (idx, line) in source.split_inclusive('\n').enumerate() {
        let current = idx + 1;
        if current == target {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let byte_end = byte_start + trimmed.len();
            let col_end = trimmed.len() + 1;
            return Span {
                line: target,
                column: 1,
                end_line: target,
                end_column: col_end,
                byte_start,
                byte_end,
            };
        }
        byte_start += line.len();
    }

    let clamped = byte_start.min(source.len());
    Span {
        line: target,
        column: 1,
        end_line: target,
        end_column: 1,
        byte_start: clamped,
        byte_end: clamped,
    }
}

/// Builds a file-level diagnostic pointing at line 1, column 1.
#[must_use]
pub fn file_diag(
    rule_id: &str,
    path: &str,
    severity: Severity,
    message: String,
    note: Option<String>,
) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: path.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity,
        message,
        note,
        fix: None,
    }
}

/// Runs all active native non-AST checks (`workflow/*`, `mise/*`,
/// `specs/budget`, and `rust/*` toolchain/docs/subprocess checks).
///
/// # Errors
///
/// Fails with [`KibanError`] when a regex, manifest, config, or subprocess
/// check fails to initialize or read repository files.
pub fn evaluate_native_checks(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();

    out.extend(workflow::evaluate_workflows(
        repo_root, plan, discovered, selectors,
    )?);
    out.extend(mise_layout::evaluate_mise_layout(
        repo_root, plan, discovered, selectors,
    )?);
    out.extend(specs::evaluate_specs_budget(
        repo_root, plan, discovered, selectors,
    )?);
    out.extend(rust_checks::evaluate_rust_checks(
        repo_root, plan, discovered, selectors,
    )?);

    Ok(out)
}

/// Looks up a rule override under either `ns/name` or `ns:name`.
#[must_use]
pub fn lookup_override<'a>(plan: &'a Plan, rule_id: &str) -> Option<&'a serde_json::Value> {
    if let Some(val) = plan.overrides.get(rule_id) {
        return Some(val);
    }
    if let Some((ns, name)) = rule_id.split_once('/') {
        let colon = format!("{ns}:{name}");
        if let Some(val) = plan.overrides.get(&colon) {
            return Some(val);
        }
    }
    None
}

/// Deserializes a typed rule or check configuration from `plan.overrides`
/// under `rule_id` (or its colon alias), returning `T::default()` when omitted.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when the override contains unknown fields or
/// values that do not match `T`.
pub fn parse_rule_config<T: DeserializeOwned + Default>(
    plan: &Plan,
    rule_id: &str,
) -> Result<T, KibanError> {
    let Some(raw) = lookup_override(plan, rule_id) else {
        return Ok(T::default());
    };
    serde_json::from_value(raw.clone())
        .map_err(|err| KibanError::Plan(format!("invalid configuration for {rule_id}: {err}")))
}

/// Returns the set of normalized IDs disabled by `plan`.
#[must_use]
pub fn normalized_disabled(plan: &Plan) -> BTreeSet<String> {
    plan.disabled
        .iter()
        .map(|entry| normalize_id(entry))
        .collect()
}
