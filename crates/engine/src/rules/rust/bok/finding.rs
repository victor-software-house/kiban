//! Self-contained semantic findings for native `@std/rust` `bok` rules.

use ctl_core::document::{Text, text};

use super::{
    ManualWithSetterLadderDefaults, NO_BOK_PASSTHROUGH_METHOD_RULE, NO_DUPLICATE_SERDE_BOK_RULE,
    NO_MANUAL_ENUM_STR_MATCH_RULE, NO_MANUAL_WITH_SETTER_LADDER_RULE,
    NO_REDUNDANT_BOK_DEFAULT_OPTION_RULE, NO_REPEATED_BOK_DEFAULT_RULE,
    NO_STATIC_TOML_LAZYLOCK_RULE,
};
use crate::rules::context::RuleFinding;

/// Typed finding returned by pure `bok` AST checks and projected once into a
/// semantic [`kiban_core::diagnostic::Diagnostic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BokFinding<'a> {
    /// `EnumStr` enum also derives or configures `serde` attributes.
    DuplicateSerdeBok,
    /// Inherent method only forwards to a generated `bok::EnumStr` method.
    BokPassthroughMethod,
    /// Struct repeats plain `#[bok(default)]` attributes past the limit.
    RepeatedBokDefault { count: usize, limit: usize },
    /// `Option<T>` field has plain `#[bok(default)]` without
    /// `#[bok(required)]`.
    RedundantBokDefaultOption,
    /// Manual unit-enum string match table replaceable by
    /// `#[derive(bok::EnumStr)]`.
    ManualEnumStrMatch,
    /// Inherent `impl` repeats sibling `with_*` setters replaceable by
    /// `#[derive(bok::With)]`.
    ManualWithSetterLadder {
        count: usize,
        config: &'a ManualWithSetterLadderDefaults,
    },
    /// `static LazyLock` parses embedded TOML or YAML at runtime.
    StaticTomlLazyLock,
}

impl RuleFinding for BokFinding<'_> {
    fn rule_id(&self) -> &'static str {
        match self {
            Self::DuplicateSerdeBok => NO_DUPLICATE_SERDE_BOK_RULE,
            Self::BokPassthroughMethod => NO_BOK_PASSTHROUGH_METHOD_RULE,
            Self::RepeatedBokDefault { count: _, limit: _ } => NO_REPEATED_BOK_DEFAULT_RULE,
            Self::RedundantBokDefaultOption => NO_REDUNDANT_BOK_DEFAULT_OPTION_RULE,
            Self::ManualEnumStrMatch => NO_MANUAL_ENUM_STR_MATCH_RULE,
            Self::ManualWithSetterLadder {
                count: _,
                config: _,
            } => NO_MANUAL_WITH_SETTER_LADDER_RULE,
            Self::StaticTomlLazyLock => NO_STATIC_TOML_LAZYLOCK_RULE,
        }
    }

    fn message(&self) -> Text {
        match self {
            Self::DuplicateSerdeBok => text! {
                "Use " code("#[bok(serde)]")
                " instead of duplicating " code("serde")
                " derive or attributes on an " code("EnumStr") " enum"
            },
            Self::BokPassthroughMethod => text! {
                "Call " code("bok::EnumStr") "'s generated "
                code(["parse_str", "as_str"], "/")
                " directly instead of a pass-through wrapper method"
            },
            Self::RepeatedBokDefault { count, limit } => text! {
                #(count) " " code("#[bok(default)]")
                " field attributes on one struct (limit " #(limit) "); hoist to "
                code("#[bok(on(_, default))]")
            },
            Self::RedundantBokDefaultOption => text! {
                "Redundant " code("#[bok(default)]") " on " code("Option<T>")
                "; " code("bok::Builder") " defaults " code("Option") " to " code("None")
            },
            Self::ManualEnumStrMatch => text! {
                "Derive " code("bok::EnumStr")
                " instead of writing a manual string/variant match method"
            },
            Self::ManualWithSetterLadder { count, config } => text! {
                "Derive " code("bok::With") " instead of writing " #(count) " manual "
                code { #(config.prefix) "*" } " field setters (limit " #(config.min_methods) ")"
            },
            Self::StaticTomlLazyLock => text! {
                "Use " code("#[derive(bok::Defaults)]")
                " instead of " code("LazyLock")
                " parsing embedded TOML/YAML at runtime"
            },
        }
    }

    fn note(&self) -> Option<Text> {
        let note = match self {
            Self::DuplicateSerdeBok => text! {
                code("bok::EnumStr") " emits " code("Serialize")
                " and zero-allocation " code("Deserialize")
                " directly from one set of canonical names, aliases, trim, and case rules via "
                code(["#[bok(serde)]", "#[bok(serialize)]", "#[bok(deserialize)]"])
                ". Enums deriving an exempt trait are skipped."
            },
            Self::BokPassthroughMethod => text! {
                "Inherent methods whose body only forwards to "
                code("Self::parse_str(arg)") " or " code("self.as_str()")
                " duplicate what " code("bok::EnumStr")
                " already generates. Trait impls and configured "
                code("exempt_methods") " are skipped."
            },
            Self::RepeatedBokDefault { count: _, limit: _ } => text! {
                "Use container-level " code("#[bok(on(_, default))]")
                " (or " code("#[bok(on(T, default))]")
                ") and opt required fields out with " code("#[bok(required)]") "."
            },
            Self::RedundantBokDefaultOption => text! {
                "Remove plain " code("#[bok(default)]") " from " code("Option<T>")
                " fields because " code("bok::Builder") " already treats " code("Option<T>")
                " as optional with " code("None") ". Keep "
                code("#[bok(default = Some(...))]") " only when supplying a non-" code("None")
                " default value."
            },
            Self::ManualEnumStrMatch => text! {
                "Replace manual unit-enum string match tables with "
                code("#[derive(bok::EnumStr)]") " and "
                code("#[bok(rename_all = ..., serde)]") "."
            },
            Self::ManualWithSetterLadder { count: _, config } => text! {
                "Replace sibling " code { #(config.prefix) "*" }
                " field-assigning setters with " code("#[derive(bok::With)]")
                " for doc comments, " code("#[must_use]") ", and zero-arg bool toggles."
            },
            Self::StaticTomlLazyLock => text! {
                "Use " code("#[derive(bok::Defaults)]") " with "
                code(r#"#[bok(defaults(file = "..."))]"#)
                " to embed typed defaults at compile time."
            },
        };
        Some(note)
    }
}
