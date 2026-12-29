#![cfg_attr(docsrs, feature(doc_cfg))]
//! Tree-sitter template matching and safe rewrite plans.

pub mod config;
pub mod matcher;
pub mod rewrite;
pub mod template;

pub use self::{
    config::{SigilOverride, StmConfig, StmConfigPatch, VariadicBounds},
    matcher::{
        CaptureSpan, MatchResult, MatchSearchReport, eval_luau_predicate, eval_luau_transform,
        find_matches, find_matches_with_hooks,
    },
    rewrite::{
        DynamicRewriteRequest, RewriteRequest, build_edit_plan_for_file,
        build_edit_plan_for_file_with_registry, render_rewrite, render_rewrite_with_registry,
    },
    template::{CompiledTemplate, PatternNode, compile_template, compile_template_with_registry},
};
