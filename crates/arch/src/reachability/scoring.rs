//! Five base scores minus 15 evidence penalties with step-by-step math.

use serde::{Deserialize, Serialize};

use super::config::ReachabilityConfig;

/// Five base score buckets for unreachable items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadSymbolClass {
    /// Private fn or method (`default = 100`).
    PrivateFunction,
    /// Private type or const (`default = 95`).
    PrivateTypeOrConst,
    /// Crate-internal item (`default = 90`).
    #[serde(rename = "internal_item")]
    InternalDecl,
    /// Unused fn param (`default = 85`).
    UnusedParam,
    /// Whole orphan source file (`default = 70`).
    OrphanedModule,
}

/// Fifteen penalties that lower proof score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenaltySignal {
    /// Dynamic reflection or serde use.
    Reflection,
    /// Macro or foreign function export.
    MacroOrFfi,
    /// Public export outside this crate or pkg.
    PublicExport,
    /// Function pointer or address taken.
    AddressTaken,
    /// Trait or interface method.
    TraitMethod,
    /// Positional struct literal in the file.
    UnkeyedStructLiteral,
    /// Padding field (`pad*` / `_pad*`).
    PadField,
    /// Peer variant in a shared enum.
    EnumPeer,
    /// Stub, `todo!`, or `panic!` body.
    StubOrPanicBody,
    /// Dynamic import in the workspace.
    DynamicImport,
    /// Parse error in a workspace file.
    ParseErrorPeer,
    /// Generated file boundary.
    GeneratedFile,
    /// Reflection tag attr.
    ReflectionTag,
    /// Feature `cfg` flag.
    CfgFlag,
    /// Partial changed-file run.
    PartialRun,
}

/// One step in the score trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfidenceStep {
    /// Short name of the base or penalty step.
    pub label: String,
    /// Positive base or negative penalty delta.
    pub delta: i32,
}

/// Computes the `[0, 100]` score and step trace for `class` minus `signals`.
#[must_use]
pub fn score_dead_symbol(
    class: DeadSymbolClass,
    signals: &[PenaltySignal],
    config: &ReachabilityConfig,
) -> (i32, Vec<ConfidenceStep>) {
    let (base_label, base_val) = match class {
        DeadSymbolClass::PrivateFunction => ("base:private_fn", config.base_scores.private_fn),
        DeadSymbolClass::PrivateTypeOrConst => (
            "base:private_type_or_const",
            config.base_scores.private_type_or_const,
        ),
        DeadSymbolClass::InternalDecl => ("base:internal_item", config.base_scores.internal_decl),
        DeadSymbolClass::UnusedParam => ("base:unused_param", config.base_scores.unused_param),
        DeadSymbolClass::OrphanedModule => {
            ("base:orphaned_module", config.base_scores.orphaned_module)
        }
    };

    let mut steps = vec![ConfidenceStep {
        label: base_label.to_owned(),
        delta: base_val,
    }];
    let mut score = base_val;

    let mut unique: Vec<PenaltySignal> = signals.to_vec();
    unique.sort();
    unique.dedup();

    for sig in unique {
        let (label, penalty) = penalty_delta(sig, config);
        if penalty == 0 {
            continue;
        }
        score -= penalty;
        steps.push(ConfidenceStep {
            label: label.to_owned(),
            delta: -penalty,
        });
    }

    (score.clamp(0, 100), steps)
}

const fn penalty_delta(sig: PenaltySignal, config: &ReachabilityConfig) -> (&'static str, i32) {
    let p = &config.penalties;
    match sig {
        PenaltySignal::Reflection => ("penalty:reflection", p.reflection),
        PenaltySignal::MacroOrFfi => ("penalty:macro_or_ffi", p.macro_or_ffi),
        PenaltySignal::PublicExport => ("penalty:public_export", p.public_export),
        PenaltySignal::AddressTaken => ("penalty:address_taken", p.address_taken),
        PenaltySignal::TraitMethod => ("penalty:trait_method", p.trait_method),
        PenaltySignal::UnkeyedStructLiteral => {
            ("penalty:unkeyed_struct_literal", p.unkeyed_struct_literal)
        }
        PenaltySignal::PadField => ("penalty:pad_field", p.pad_field),
        PenaltySignal::EnumPeer => ("penalty:enum_peer", p.enum_peer),
        PenaltySignal::StubOrPanicBody => ("penalty:stub_or_panic_body", p.stub_or_panic_body),
        PenaltySignal::DynamicImport => ("penalty:dynamic_import", p.dynamic_import),
        PenaltySignal::ParseErrorPeer => ("penalty:parse_error_peer", p.parse_error_peer),
        PenaltySignal::GeneratedFile => ("penalty:generated_file", p.generated_file),
        PenaltySignal::ReflectionTag => ("penalty:reflection_tag", p.reflection_tag),
        PenaltySignal::CfgFlag => ("penalty:cfg_flag", p.cfg_flag),
        PenaltySignal::PartialRun => ("penalty:partial_run", p.partial_run),
    }
}
