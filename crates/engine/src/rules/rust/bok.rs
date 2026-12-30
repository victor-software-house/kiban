//! Native `@std/rust` rules for `bok`.
//!
//! Defaults load from `src/assets/rust_bok_defaults.toml` via
//! [`bok::Defaults`]. Override any field per rule in `.kiban/init.luau` with
//! `configure "rust/<rule>" { ... }`.

mod checks;
mod finding;

use bok::Defaults;
use kiban_core::{
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::Node;
use serde::{Deserialize, de::DeserializeOwned};

use self::checks::{
    check_no_bok_passthrough_method, check_no_duplicate_serde_bok, check_no_manual_enum_str_match,
    check_no_manual_with_setter_ladder, check_no_redundant_bok_default_option,
    check_no_repeated_bok_default, check_no_static_toml_lazylock,
};
use super::hygiene::{EmptyOptions, ResolvedRule, resolve_rule_config};
use crate::rules::context::{RuleContext, RuleFinding};

/// Rule ID for duplicate `serde` derives or attributes on `EnumStr`.
pub const NO_DUPLICATE_SERDE_BOK_RULE: &str = "rust/no-duplicate-serde-bok";
/// Rule ID for pass-through wrappers around `bok::EnumStr` methods.
pub const NO_BOK_PASSTHROUGH_METHOD_RULE: &str = "rust/no-bok-passthrough-method";
/// Rule ID suggesting `#[bok(on(_, default))]` over repeated field defaults.
pub const NO_REPEATED_BOK_DEFAULT_RULE: &str = "rust/no-repeated-bok-default";
/// Rule ID for redundant plain `#[bok(default)]` on `Option<T>` fields.
pub const NO_REDUNDANT_BOK_DEFAULT_OPTION_RULE: &str = "rust/no-redundant-bok-default-option";
/// Rule ID for manual string/unit-enum match tables.
pub const NO_MANUAL_ENUM_STR_MATCH_RULE: &str = "rust/no-manual-enum-str-match";
/// Rule ID for manual `with_*` setter ladders.
pub const NO_MANUAL_WITH_SETTER_LADDER_RULE: &str = "rust/no-manual-with-setter-ladder";
/// Rule ID for `LazyLock` parsing embedded TOML or YAML at runtime.
pub const NO_STATIC_TOML_LAZYLOCK_RULE: &str = "rust/no-static-toml-lazylock";

/// Defaults and overridable options for `rust/no-duplicate-serde-bok`.
#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "duplicate_serde_bok"
))]
#[serde(default, deny_unknown_fields)]
pub struct DuplicateSerdeBokDefaults {
    /// Derive names that exempt an enum from this rule.
    pub exempt_derives: Vec<String>,
    /// Container `#[serde(...)]` keys that duplicate `bok`.
    pub enum_serde_keys: Vec<String>,
    /// Variant `#[serde(...)]` keys that duplicate `bok`.
    pub variant_serde_keys: Vec<String>,
}

/// Defaults and overridable options for `rust/no-bok-passthrough-method`.
#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "bok_passthrough_method"
))]
#[serde(default, deny_unknown_fields)]
pub struct BokPassthroughDefaults {
    /// Generated `bok::EnumStr` method names checked for forwarding.
    pub forwarded_methods: Vec<String>,
    /// Inherent method names skipped by this rule.
    pub exempt_methods: Vec<String>,
}

/// Defaults and overridable options for `rust/no-repeated-bok-default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "repeated_bok_default"
))]
#[serde(default, deny_unknown_fields)]
pub struct RepeatedBokDefaultDefaults {
    /// Minimum plain `#[bok(default)]` attributes on one struct before warning.
    pub min_fields: usize,
}

/// Defaults and overridable options for `rust/no-manual-enum-str-match`.
#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "manual_enum_str_match"
))]
#[serde(default, deny_unknown_fields)]
pub struct ManualEnumStrMatchDefaults {
    /// Minimum unit-variant arms before flagging a manual match.
    pub min_variants: usize,
    /// Inherent enum-to-string method names checked by this rule.
    pub as_str_methods: Vec<String>,
    /// Inherent string-to-enum method names checked by this rule.
    pub parse_methods: Vec<String>,
}

/// Defaults and overridable options for `rust/no-manual-with-setter-ladder`.
#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "manual_with_setter_ladder"
))]
#[serde(default, deny_unknown_fields)]
pub struct ManualWithSetterLadderDefaults {
    /// Minimum sibling setter methods in one `impl` before flagging.
    pub min_methods: usize,
    /// Required name prefix for setters (default `"with_"`).
    pub prefix: String,
}

/// Defaults and overridable options for `rust/no-static-toml-lazylock`.
#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_bok_defaults.toml",
    section = "static_toml_lazylock"
))]
#[serde(default, deny_unknown_fields)]
pub struct StaticTomlLazyLockDefaults {
    /// Parser paths flagged when fed embedded config text.
    pub embed_parse_fns: Vec<String>,
}

type RuleSlot<T> = Option<ResolvedRule<T>>;

/// Compiled native Rust `bok` rules.
#[derive(Debug, Default)]
pub(super) struct BokRules {
    duplicate_serde_bok: RuleSlot<DuplicateSerdeBokDefaults>,
    bok_passthrough_method: RuleSlot<BokPassthroughDefaults>,
    repeated_bok_default: RuleSlot<RepeatedBokDefaultDefaults>,
    redundant_bok_default_option: RuleSlot<EmptyOptions>,
    manual_enum_str_match: RuleSlot<ManualEnumStrMatchDefaults>,
    manual_with_setter_ladder: RuleSlot<ManualWithSetterLadderDefaults>,
    static_toml_lazylock: RuleSlot<StaticTomlLazyLockDefaults>,
}

impl BokRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        Ok(Self {
            duplicate_serde_bok: resolve_rule_config(
                plan,
                NO_DUPLICATE_SERDE_BOK_RULE,
                Severity::Error,
            )?,
            bok_passthrough_method: resolve_rule_config(
                plan,
                NO_BOK_PASSTHROUGH_METHOD_RULE,
                Severity::Error,
            )?,
            repeated_bok_default: resolve_validated(
                plan,
                NO_REPEATED_BOK_DEFAULT_RULE,
                Severity::Warn,
                |cfg: &RepeatedBokDefaultDefaults| {
                    validate_min_count(NO_REPEATED_BOK_DEFAULT_RULE, "min_fields", cfg.min_fields)
                },
            )?,
            redundant_bok_default_option: resolve_rule_config(
                plan,
                NO_REDUNDANT_BOK_DEFAULT_OPTION_RULE,
                Severity::Error,
            )?,
            manual_enum_str_match: resolve_validated(
                plan,
                NO_MANUAL_ENUM_STR_MATCH_RULE,
                Severity::Error,
                |cfg: &ManualEnumStrMatchDefaults| {
                    validate_min_count(
                        NO_MANUAL_ENUM_STR_MATCH_RULE,
                        "min_variants",
                        cfg.min_variants,
                    )
                },
            )?,
            manual_with_setter_ladder: resolve_validated(
                plan,
                NO_MANUAL_WITH_SETTER_LADDER_RULE,
                Severity::Error,
                |cfg: &ManualWithSetterLadderDefaults| {
                    validate_min_count(
                        NO_MANUAL_WITH_SETTER_LADDER_RULE,
                        "min_methods",
                        cfg.min_methods,
                    )?;
                    if cfg.prefix.trim().is_empty() {
                        return Err(KibanError::invalid_option(
                            NO_MANUAL_WITH_SETTER_LADDER_RULE,
                            "prefix",
                            "must be a non-empty method prefix",
                        ));
                    }
                    Ok(())
                },
            )?,
            static_toml_lazylock: resolve_rule_config(
                plan,
                NO_STATIC_TOML_LAZYLOCK_RULE,
                Severity::Warn,
            )?,
        })
    }

    pub(super) const fn is_active(&self) -> bool {
        self.duplicate_serde_bok.is_some()
            || self.bok_passthrough_method.is_some()
            || self.repeated_bok_default.is_some()
            || self.redundant_bok_default_option.is_some()
            || self.manual_enum_str_match.is_some()
            || self.manual_with_setter_ladder.is_some()
            || self.static_toml_lazylock.is_some()
    }

    pub(super) fn check_node(&self, node: Node<'_>, ctx: &mut RuleContext<'_>) {
        match node.kind() {
            "enum_item" => {
                check_slot(
                    self.duplicate_serde_bok.as_ref(),
                    node,
                    ctx,
                    check_no_duplicate_serde_bok,
                );
            }
            "struct_item" => {
                check_slot(
                    self.repeated_bok_default.as_ref(),
                    node,
                    ctx,
                    |cfg, node, source| check_no_repeated_bok_default(*cfg, node, source),
                );
            }
            "field_declaration" => {
                check_slot(
                    self.redundant_bok_default_option.as_ref(),
                    node,
                    ctx,
                    |_, node, source| check_no_redundant_bok_default_option(node, source),
                );
            }
            "function_item" => {
                check_slot(
                    self.bok_passthrough_method.as_ref(),
                    node,
                    ctx,
                    check_no_bok_passthrough_method,
                );
                check_slot(
                    self.manual_enum_str_match.as_ref(),
                    node,
                    ctx,
                    check_no_manual_enum_str_match,
                );
            }
            "impl_item" => {
                check_slot(
                    self.manual_with_setter_ladder.as_ref(),
                    node,
                    ctx,
                    check_no_manual_with_setter_ladder,
                );
            }
            "static_item" => {
                check_slot(
                    self.static_toml_lazylock.as_ref(),
                    node,
                    ctx,
                    check_no_static_toml_lazylock,
                );
            }
            _ => {}
        }
    }
}

fn check_slot<'a, T, F: RuleFinding>(
    slot: Option<&'a ResolvedRule<T>>,
    node: Node<'_>,
    ctx: &mut RuleContext<'_>,
    check: impl FnOnce(&'a T, Node<'_>, &[u8]) -> Option<F>,
) {
    if let Some(rule) = slot {
        let finding = check(&rule.options, node, ctx.source());
        ctx.report_if(node, rule.severity, finding);
    }
}

fn resolve_validated<T>(
    plan: &Plan,
    rule_id: &str,
    default_severity: Severity,
    validate: impl FnOnce(&T) -> Result<(), KibanError>,
) -> Result<Option<ResolvedRule<T>>, KibanError>
where
    T: DeserializeOwned + Default,
{
    let Some(resolved) = resolve_rule_config::<T>(plan, rule_id, default_severity)? else {
        return Ok(None);
    };
    validate(&resolved.options)?;
    Ok(Some(resolved))
}

fn validate_min_count(rule_id: &str, option_key: &str, value: usize) -> Result<(), KibanError> {
    if value == 0 {
        return Err(KibanError::out_of_range(
            format!("{rule_id}.{option_key}"),
            value,
            "must be at least 1",
        ));
    }
    Ok(())
}
