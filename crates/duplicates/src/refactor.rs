//! Cross-file clone extraction, dataflow checks, and
//! [`kiban_core::plan::EditPlan`] output.

pub mod anti_unify;
pub mod config;
pub mod dataflow;
mod mutation;
pub mod oracle;
mod render;
mod scope;

pub use self::{
    anti_unify::{
        CloneSite, NotApplicableReason, PlacementCandidate, RefactorOutcome, plan_extract_refactor,
        plan_extract_refactor_with_oracle,
    },
    config::RefactorConfig,
    dataflow::{
        ExitPlan, OutputPresence, RecoveryMode, RustReturnShape, VarBindingPlan, VarFlowBits,
        classify_var_dataflow, prune_overridden_outputs, synthesize_exits,
    },
    oracle::TypeOracle,
};
