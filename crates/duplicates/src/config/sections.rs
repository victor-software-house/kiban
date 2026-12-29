//! Nested settings for lexical spaces, noise guards, and copy rank.

use bok::{Defaults, Partial, With};
use kiban_core::error::KibanError;
use serde::Deserialize;

use super::DUPLICATES_RULE;

/// Five Scope-Partitioned Parameterized Syntax Tree (SPST) lexical spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "spaces"),
    partial(
        name = "SpaceConfigPatch",
        derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "explicit per-space boolean switches map one-to-one to the five SPST spaces"
)]
pub struct SpaceConfig {
    /// Rename local variables and parameter names.
    #[bok(partial(attr(serde(alias = "value"))))]
    pub locals: bool,
    /// Rename field and property accesses in their own space.
    pub member: bool,
    /// Rename loop, jump, and argument labels in their own space.
    pub label: bool,
    /// Rename type and generic parameter names in their own space.
    #[bok(partial(attr(serde(alias = "type"))))]
    pub type_names: bool,
    /// Rename recursive self-calls to the enclosing function or type.
    #[bok(partial(attr(serde(alias = "self"))))]
    pub self_name: bool,
}

/// Tunable language noise guards for clone extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "noise_guards"),
    partial(
        name = "NoiseGuardsPatch",
        derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent user-configurable noise guard switches"
)]
pub struct NoiseGuards {
    /// Give zero token weight to punctuation and delimiter leaves.
    pub zero_weight_delimiters: bool,
    /// Disable sibling statement windows inside class, struct, or trait bodies.
    pub skip_class_member_windows: bool,
    /// Skip bodyless Swift stored and protocol property declarations.
    pub skip_swift_stored_props: bool,
    /// Skip `.swiftinterface` generated header files.
    pub skip_swift_interfaces: bool,
    /// Skip constructor declarations.
    pub skip_constructors: bool,
    /// Skip docstrings and doc comments.
    pub skip_docstrings: bool,
    /// Collapse internal newlines inside multi-line string literals when
    /// counting lines.
    pub collapse_multiline_literals: bool,
    /// Skip sliding windows of trivial single-expression `match` or `switch`
    /// lookup arms.
    pub skip_lookup_switch_windows: bool,
}

/// Tunable weights that rank the best shared copy in each clone group.
#[derive(Debug, Clone, PartialEq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "canonical_weights"),
    partial(
        name = "CanonicalWeightsPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
pub struct CanonicalWeights {
    /// Score bonus for public or exported declarations.
    pub exported: f64,
    /// Score bonus when a path contains a shared-module segment.
    pub shared_module: f64,
    /// Weight multiplied by `ln(1 + fan_in)` from the workspace index.
    pub fan_in: f64,
    /// Path segments counted as shared or core homes.
    pub shared_paths: Vec<String>,
}

impl CanonicalWeights {
    pub(super) fn validate(&self) -> Result<(), KibanError> {
        for (key, value) in [
            ("exported", self.exported),
            ("shared_module", self.shared_module),
            ("fan_in", self.fan_in),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(KibanError::invalid_option(
                    DUPLICATES_RULE,
                    key,
                    "must be a non-negative number",
                ));
            }
        }
        Ok(())
    }
}
