//! Settings, five base scores, and 15 penalties for dead code.

use kiban_core::{define_overlay_struct, error::KibanError, plan::Severity};
use serde_json::Value;

/// Default min score to report dead code.
pub const DEFAULT_MIN_CONFIDENCE: i32 = 80;

define_overlay_struct! {
    /// Five base scores before penalties.
    #[derive(Copy, Eq)]
    pub struct BaseScores / BaseScoresOverlay {
        /// Private function (`default = 100`).
        pub private_fn: i32 => i32 = 100,
        /// Private type or const (`default = 95`).
        pub private_type_or_const: i32 => i32 = 95,
        /// Internal decl (`default = 90`).
        #[serde(rename = "internal_item")]
        pub internal_decl: i32 => i32 = 90,
        /// Unused param (`default = 85`).
        pub unused_param: i32 => i32 = 85,
        /// Whole orphan file (`default = 70`).
        pub orphaned_module: i32 => i32 = 70,
    }
}

impl Eq for BaseScoresOverlay {}

define_overlay_struct! {
    /// Fifteen configurable evidence penalties subtracted from base scores.
    #[derive(Copy, Eq)]
    pub struct PenaltyTable / PenaltyTableOverlay {
        /// Reflection or dynamic serialization usage (`default = 40`).
        pub reflection: i32 => i32 = 40,
        /// Macro or foreign-function export (`default = 45`).
        pub macro_or_ffi: i32 => i32 = 45,
        /// Public export visible to external callers (`default = 30`).
        pub public_export: i32 => i32 = 30,
        /// Function pointer or address taken (`default = 35`).
        pub address_taken: i32 => i32 = 35,
        /// Trait, protocol, or interface conformance method (`default = 40`).
        pub trait_method: i32 => i32 = 40,
        /// Unkeyed positional struct literal (`default = 25`).
        pub unkeyed_struct_literal: i32 => i32 = 25,
        /// Struct padding field (`pad*` / `_pad*`) (`default = 50`).
        pub pad_field: i32 => i32 = 50,
        /// Sibling enum variant peer (`default = 25`).
        pub enum_peer: i32 => i32 = 25,
        /// Stub, `todo!`, or `panic!` body (`default = 30`).
        pub stub_or_panic_body: i32 => i32 = 30,
        /// Dynamic import present in workspace (`default = 25`).
        pub dynamic_import: i32 => i32 = 25,
        /// Parse error present in peer file (`default = 25`).
        pub parse_error_peer: i32 => i32 = 25,
        /// Generated file boundary (`default = 35`).
        pub generated_file: i32 => i32 = 35,
        /// Reflection tag attribute (`default = 30`).
        pub reflection_tag: i32 => i32 = 30,
        /// Conditional compilation `cfg` flag (`default = 30`).
        pub cfg_flag: i32 => i32 = 30,
        /// Partial or changed-file-only run (`default = 30`).
        pub partial_run: i32 => i32 = 30,
    }
}

impl Eq for PenaltyTableOverlay {}

define_overlay_struct! {
    /// Configurable settings for dual-root reachability (`configure
    /// "reachability"`).
    #[derive(Eq)]
    pub struct ReachabilityConfig / ReachabilityOverlay {
        /// Master toggle (`default = true`).
        pub enabled: bool => bool = true,
        /// Minimum confidence in `[0, 100]` required to emit a finding (`default =
        /// 80`).
        pub min_confidence: i32 => i32 = DEFAULT_MIN_CONFIDENCE,
        /// Diagnostic severity (`default = warn`).
        pub severity: Severity => Severity = Severity::Warn,
        /// Extra root path or symbol globs declared in `.kiban/init.luau`.
        pub roots: Vec<String> => Vec<String> = Vec::new(),
        /// Five base confidence scores.
        pub base_scores: BaseScores => BaseScoresOverlay = BaseScores::default(),
        /// Fifteen evidence penalties.
        pub penalties: PenaltyTable => PenaltyTableOverlay = PenaltyTable::default(),
    }
}

impl Eq for ReachabilityOverlay {}

impl ReachabilityConfig {
    /// Parses overrides from `configure "reachability" { ... }` over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when an override field is invalid.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        Self::default().apply_json_override(val)
    }

    /// Layers a JSON override table over `self` and validates bounds.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when an override field is invalid.
    pub fn apply_json_override(self, val: &Value) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::Plan(
                "`reachability` override must be a table".to_owned(),
            ));
        }
        let overlay: ReachabilityOverlay = serde_json::from_value(val.clone())
            .map_err(|err| KibanError::parse("reachability override", err))?;
        let cfg = self.with_overlay(overlay);
        if (0..=100).contains(&cfg.min_confidence) {
            Ok(cfg)
        } else {
            Err(KibanError::out_of_range(
                "reachability.min_confidence",
                cfg.min_confidence,
                "must be an integer in 0..=100",
            ))
        }
    }
}
