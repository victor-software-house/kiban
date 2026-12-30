//! Inline policy example verification at config load.

use kiban_core::error::KibanError;

use super::{
    compile_slice_regex, independence_violates, layer_edge_violates, matches_any_pattern,
    matches_waiver, protected_violates,
};
use crate::config::{ArchConfig, RuleExamples};

fn check_examples(
    section: &str,
    rule_name: &str,
    examples: &RuleExamples,
    is_violation: impl Fn(&str, &str) -> bool,
) -> Result<(), KibanError> {
    for (src, dst) in &examples.allow {
        if is_violation(src, dst) {
            return Err(KibanError::invalid_option(
                section,
                rule_name,
                format!("allow example rejected: {src} -> {dst}"),
            ));
        }
    }
    for (src, dst) in &examples.deny {
        if !is_violation(src, dst) {
            return Err(KibanError::invalid_option(
                section,
                rule_name,
                format!("deny example passed: {src} -> {dst}"),
            ));
        }
    }
    Ok(())
}

/// Checks if each `examples` allow/deny edge matches its rule.
///
/// # Errors
///
/// Fails with [`KibanError::InvalidOption`] when an example does not match.
pub fn validate_policy_examples(config: &ArchConfig) -> Result<(), KibanError> {
    for spec in &config.layers {
        check_examples(
            "architecture.layers",
            &spec.meta.name,
            &spec.examples,
            |src, dst| layer_edge_violates(spec, src, dst),
        )?;
    }

    for rule in &config.forbidden {
        check_examples(
            "architecture.forbidden",
            &rule.meta.name,
            &rule.examples,
            |src, dst| {
                matches_any_pattern(&rule.from, src)
                    && matches_any_pattern(&rule.to, dst)
                    && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            },
        )?;
    }

    for rule in &config.independence {
        let slice_re = compile_slice_regex(rule)?;
        check_examples(
            "architecture.independence",
            &rule.meta.name,
            &rule.examples,
            |src, dst| {
                independence_violates(rule, slice_re.as_ref(), src, dst)
                    && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            },
        )?;
    }

    for rule in &config.protected {
        check_examples(
            "architecture.protected",
            &rule.meta.name,
            &rule.examples,
            |src, dst| {
                protected_violates(rule, src, dst)
                    && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            },
        )?;
    }

    Ok(())
}
