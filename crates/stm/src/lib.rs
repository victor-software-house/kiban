#![cfg_attr(docsrs, feature(doc_cfg))]
//! Tree-sitter template matching and safe rewrite plans.

pub mod config;
pub mod matcher;
pub mod rewrite;
pub mod template;

pub use self::{
    config::{SigilOverride, StmConfig, VariadicBounds},
    matcher::{
        CaptureSpan, MatchResult, MatchSearchReport, eval_luau_predicate, eval_luau_transform,
        find_matches, find_matches_with_hooks,
    },
    rewrite::{RewriteRequest, build_edit_plan_for_file, render_rewrite},
    template::{CompiledTemplate, PatternNode, compile_template},
};
