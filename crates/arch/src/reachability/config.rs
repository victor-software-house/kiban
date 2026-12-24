//! Settings, five base scores, and 15 penalties for dead code.

use kiban_core::error::KibanError;
use kiban_core::plan::Severity;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default min score to report dead code.
pub const DEFAULT_MIN_CONFIDENCE: i32 = 80;

/// Five base scores before penalties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BaseScores {
    /// Private function (`default = 100`).
    pub private_fn: i32,
    /// Private type or const (`default = 95`).
    pub private_type_or_const: i32,
    /// Internal decl (`default = 90`).
    #[serde(rename = "internal_item")]
    pub internal_decl: i32,
    /// Unused param (`default = 85`).
    pub unused_param: i32,
    /// Whole orphan file (`default = 70`).
    pub orphaned_module: i32,
}

impl Default for BaseScores {
    fn default() -> Self {
        Self {
            private_fn: 100,
            private_type_or_const: 95,
            internal_decl: 90,
            unused_param: 85,
            orphaned_module: 70,
        }
    }
}

/// Fifteen configurable evidence penalties subtracted from base scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PenaltyTable {
    /// Reflection or dynamic serialization usage (`default = 40`).
    pub reflection: i32,
    /// Macro or foreign-function export (`default = 45`).
    pub macro_or_ffi: i32,
    /// Public export visible to external callers (`default = 30`).
    pub public_export: i32,
    /// Function pointer or address taken (`default = 35`).
    pub address_taken: i32,
    /// Trait, protocol, or interface conformance method (`default = 40`).
    pub trait_method: i32,
    /// Unkeyed positional struct literal (`default = 25`).
    pub unkeyed_struct_literal: i32,
    /// Struct padding field (`pad*` / `_pad*`) (`default = 50`).
    pub pad_field: i32,
    /// Sibling enum variant peer (`default = 25`).
    pub enum_peer: i32,
    /// Stub, `todo!`, or `panic!` body (`default = 30`).
    pub stub_or_panic_body: i32,
    /// Dynamic import present in workspace (`default = 25`).
    pub dynamic_import: i32,
    /// Parse error present in peer file (`default = 25`).
    pub parse_error_peer: i32,
    /// Generated file boundary (`default = 35`).
    pub generated_file: i32,
    /// Reflection tag attribute (`default = 30`).
    pub reflection_tag: i32,
    /// Conditional compilation `cfg` flag (`default = 30`).
    pub cfg_flag: i32,
    /// Partial or changed-file-only run (`default = 30`).
    pub partial_run: i32,
}

impl Default for PenaltyTable {
    fn default() -> Self {
        Self {
            reflection: 40,
            macro_or_ffi: 45,
            public_export: 30,
            address_taken: 35,
            trait_method: 40,
            unkeyed_struct_literal: 25,
            pad_field: 50,
            enum_peer: 25,
            stub_or_panic_body: 30,
            dynamic_import: 25,
            parse_error_peer: 25,
            generated_file: 35,
            reflection_tag: 30,
            cfg_flag: 30,
            partial_run: 30,
        }
    }
}

/// Configurable settings for dual-root reachability (`configure
/// "reachability"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReachabilityConfig {
    /// Master toggle (`default = true`).
    pub enabled: bool,
    /// Minimum confidence in `[0, 100]` required to emit a finding (`default =
    /// 80`).
    pub min_confidence: i32,
    /// Diagnostic severity (`default = warn`).
    pub severity: Severity,
    /// Extra root path or symbol globs declared in `.kiban/init.luau`.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Five base confidence scores.
    #[serde(default)]
    pub base_scores: BaseScores,
    /// Fifteen evidence penalties.
    #[serde(default)]
    pub penalties: PenaltyTable,
}

impl Default for ReachabilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_confidence: DEFAULT_MIN_CONFIDENCE,
            severity: Severity::Warn,
            roots: Vec::new(),
            base_scores: BaseScores::default(),
            penalties: PenaltyTable::default(),
        }
    }
}

impl ReachabilityConfig {
    /// Parses overrides from `configure "reachability" { ... }`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when an override field is invalid.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::Plan(
                "`reachability` override must be a table".to_owned(),
            ));
        }
        let cfg: Self = serde_json::from_value(val.clone())
            .map_err(|err| KibanError::Plan(format!("invalid `reachability` override: {err}")))?;
        if !(0..=100).contains(&cfg.min_confidence) {
            return Err(KibanError::Plan(
                "reachability.min_confidence must be an integer in 0..=100".to_owned(),
            ));
        }
        Ok(cfg)
    }
}
