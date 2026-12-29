//! Native repository policy, budget, commit, and Rust toolchain checks.

pub mod commit_msg;
pub mod mise_layout;
pub mod rust_checks;
pub mod specs;

use std::{collections::BTreeSet, num::NonZeroUsize, path::Path};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    error::KibanError,
    plan::{Plan, Severity},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::files::DiscoveredFile;

/// Normalized rule or check selector parsed from CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    raw: String,
    normalized: String,
}

enum SelectorPattern<'a> {
    All,
    Namespace(&'a str),
    Prefix(&'a str),
    Exact(&'a str),
}

impl Selector {
    /// Parses one CLI selector such as `mise/*`, `rust:structure`, or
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

    fn pattern(&self) -> SelectorPattern<'_> {
        match self.normalized.as_str() {
            "all" | "*" => SelectorPattern::All,
            norm => norm
                .strip_suffix("/*")
                .map(SelectorPattern::Namespace)
                .or_else(|| norm.strip_suffix('*').map(SelectorPattern::Prefix))
                .unwrap_or(SelectorPattern::Exact(norm)),
        }
    }

    /// Returns true when `rule_id` matches this selector.
    #[must_use]
    pub fn matches_id(&self, rule_id: &str) -> bool {
        let candidate = normalize_id(rule_id);
        match self.pattern() {
            SelectorPattern::All => true,
            SelectorPattern::Namespace(prefix) => {
                candidate == prefix
                    || candidate
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
            }
            SelectorPattern::Prefix(prefix) => candidate.starts_with(prefix),
            SelectorPattern::Exact(exact) => candidate == exact,
        }
    }

    /// Returns true when any rule starting with `namespace/` could match.
    #[must_use]
    pub fn matches_namespace(&self, namespace: &str) -> bool {
        let ns = normalize_id(namespace);
        match self.pattern() {
            SelectorPattern::All => true,
            SelectorPattern::Namespace(prefix) => prefix == ns,
            SelectorPattern::Prefix(prefix) => {
                ns.starts_with(prefix) || prefix.starts_with(&format!("{ns}/"))
            }
            SelectorPattern::Exact(exact) => {
                exact == ns
                    || exact
                        .strip_prefix(&ns)
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        }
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
    !is_disabled(plan, rule_id)
        && (selectors.is_empty() || selectors.iter().any(|sel| sel.matches_id(rule_id)))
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
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

/// Runs all active native non-AST checks (`mise/*`, `specs/budget`, and
/// `rust/*` toolchain/docs/subprocess checks).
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
pub fn lookup_override<'a>(plan: &'a Plan, rule_id: &str) -> Option<&'a Value> {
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
/// Fails with [`KibanError::Parse`] when the override contains unknown fields
/// or values that do not match `T`.
pub fn parse_rule_config<T: DeserializeOwned + Default>(
    plan: &Plan,
    rule_id: &str,
) -> Result<T, KibanError> {
    let Some(raw) = lookup_override(plan, rule_id) else {
        return Ok(T::default());
    };
    serde_json::from_value(raw.clone())
        .map_err(|err| KibanError::parse(format!("configuration for {rule_id}"), err))
}

/// Validated warning and failure threshold pair where `0` disables a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThresholdPair {
    /// Warning threshold (`None` when disabled with `0`).
    pub(crate) warn: Option<NonZeroUsize>,
    /// Failure threshold (`None` when disabled with `0`).
    pub(crate) fail: Option<NonZeroUsize>,
}

/// Builds a [`TextEdit`] replacing the exact byte range covered by `span`.
pub(crate) const fn text_edit_for_span(span: Span, replacement: String) -> TextEdit {
    replace_bytes(span.byte_start, span.byte_end, replacement)
}

const fn replace_bytes(byte_start: usize, byte_end: usize, replacement: String) -> TextEdit {
    TextEdit {
        byte_start,
        byte_end,
        replacement,
    }
}

/// Inputs for resolving an optional warn/fail threshold pair against defaults.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ThresholdSpec<'a> {
    pub(crate) rule: &'a str,
    pub(crate) warn_key: &'a str,
    pub(crate) fail_key: &'a str,
    pub(crate) warn: Option<usize>,
    pub(crate) fail: Option<usize>,
    pub(crate) default_warn: usize,
    pub(crate) default_fail: usize,
    pub(crate) upper_bound: Option<usize>,
}

impl<'a> ThresholdSpec<'a> {
    pub(crate) const fn new(
        rule: &'a str,
        warn_key: &'a str,
        fail_key: &'a str,
        warn: Option<usize>,
        fail: Option<usize>,
        default_warn: usize,
        default_fail: usize,
    ) -> Self {
        Self {
            rule,
            warn_key,
            fail_key,
            warn,
            fail,
            default_warn,
            default_fail,
            upper_bound: None,
        }
    }

    #[cfg(feature = "rust")]
    pub(crate) const fn with_upper_bound(mut self, bound: usize) -> Self {
        self.upper_bound = Some(bound);
        self
    }
}

impl ThresholdPair {
    /// Resolves optional `warn` and `fail` thresholds against defaults.
    ///
    /// Rejects values above `upper_bound` and explicit `warn > fail`, while
    /// clamping a defaulted `warn` down to a smaller explicit `fail` so
    /// tightening only the failure limit stays valid.
    pub(crate) fn resolve(spec: ThresholdSpec<'_>) -> Result<Self, KibanError> {
        if let Some(bound) = spec.upper_bound {
            for (key, value) in [(spec.warn_key, spec.warn), (spec.fail_key, spec.fail)] {
                if let Some(val) = value
                    && val > bound
                {
                    return Err(KibanError::out_of_range(
                        format!("{}.{key}", spec.rule),
                        val,
                        format!("must be at most {bound}"),
                    ));
                }
            }
        }

        let fail_raw = spec.fail.unwrap_or(spec.default_fail);
        let warn_raw = match spec.warn {
            Some(warn) => warn,
            None if fail_raw > 0 => spec.default_warn.min(fail_raw),
            None => spec.default_warn,
        };

        let warn = NonZeroUsize::new(warn_raw);
        let fail = NonZeroUsize::new(fail_raw);
        if let (Some(warn_limit), Some(fail_limit)) = (warn, fail)
            && fail_limit < warn_limit
        {
            return Err(KibanError::out_of_range(
                format!("{}.{}", spec.rule, spec.fail_key),
                fail_limit,
                format!("must be at least {} ({warn_limit})", spec.warn_key),
            ));
        }

        Ok(Self { warn, fail })
    }

    /// Returns true when at least one threshold is active.
    #[cfg(feature = "rust")]
    pub(crate) const fn is_enabled(self) -> bool {
        self.warn.is_some() || self.fail.is_some()
    }
}

/// Returns the set of normalized IDs disabled by `plan`.
#[must_use]
pub fn normalized_disabled(plan: &Plan) -> BTreeSet<String> {
    plan.disabled
        .iter()
        .map(|entry| normalize_id(entry))
        .collect()
}

#[cfg(test)]
mod tests;
