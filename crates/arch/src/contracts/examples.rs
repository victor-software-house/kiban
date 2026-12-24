//! Inline policy example verification at config load.

use kiban_core::error::KibanError;

use super::{
    compile_slice_regex, independence_violates, layer_edge_violates, matches_any_pattern,
    matches_waiver, protected_violates,
};
use crate::config::ArchConfig;

/// Checks if each `examples` allow/deny edge matches its rule.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when an example does not match.
pub fn validate_policy_examples(config: &ArchConfig) -> Result<(), KibanError> {
    for spec in &config.layers {
        for (src, dst) in &spec.examples.allow {
            if layer_edge_violates(spec, src, dst) {
                return Err(KibanError::Plan(format!(
                    "architecture.layers {:?} allow example rejected: {src} -> {dst}",
                    spec.name
                )));
            }
        }
        for (src, dst) in &spec.examples.deny {
            if !layer_edge_violates(spec, src, dst) {
                return Err(KibanError::Plan(format!(
                    "architecture.layers {:?} deny example passed: {src} -> {dst}",
                    spec.name
                )));
            }
        }
    }

    for rule in &config.forbidden {
        for (src, dst) in &rule.examples.allow {
            if matches_any_pattern(&rule.from, src)
                && matches_any_pattern(&rule.to, dst)
                && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            {
                return Err(KibanError::Plan(format!(
                    "architecture.forbidden {:?} allow example rejected: {src} -> {dst}",
                    rule.name
                )));
            }
        }
        for (src, dst) in &rule.examples.deny {
            if !(matches_any_pattern(&rule.from, src)
                && matches_any_pattern(&rule.to, dst)
                && matches_waiver(&rule.ignore_imports, src, dst).is_none())
            {
                return Err(KibanError::Plan(format!(
                    "architecture.forbidden {:?} deny example passed: {src} -> {dst}",
                    rule.name
                )));
            }
        }
    }

    for rule in &config.independence {
        let slice_re = compile_slice_regex(rule)?;
        for (src, dst) in &rule.examples.allow {
            if independence_violates(rule, slice_re.as_ref(), src, dst)
                && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            {
                return Err(KibanError::Plan(format!(
                    "architecture.independence {:?} allow example rejected: {src} -> {dst}",
                    rule.name
                )));
            }
        }
        for (src, dst) in &rule.examples.deny {
            if !independence_violates(rule, slice_re.as_ref(), src, dst)
                || matches_waiver(&rule.ignore_imports, src, dst).is_some()
            {
                return Err(KibanError::Plan(format!(
                    "architecture.independence {:?} deny example passed: {src} -> {dst}",
                    rule.name
                )));
            }
        }
    }

    for rule in &config.protected {
        for (src, dst) in &rule.examples.allow {
            if protected_violates(rule, src, dst)
                && matches_waiver(&rule.ignore_imports, src, dst).is_none()
            {
                return Err(KibanError::Plan(format!(
                    "architecture.protected {:?} allow example rejected: {src} -> {dst}",
                    rule.name
                )));
            }
        }
        for (src, dst) in &rule.examples.deny {
            if !protected_violates(rule, src, dst)
                || matches_waiver(&rule.ignore_imports, src, dst).is_some()
            {
                return Err(KibanError::Plan(format!(
                    "architecture.protected {:?} deny example passed: {src} -> {dst}",
                    rule.name
                )));
            }
        }
    }

    Ok(())
}
