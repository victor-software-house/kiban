#![cfg_attr(docsrs, feature(doc_cfg))]
//! Tree-sitter template matching and safe rewrite plans.

pub mod config;
pub mod matcher;
pub mod rewrite;
pub mod template;

pub use self::config::{SigilOverride, StmConfig, VariadicBounds};
pub use self::matcher::{
    CaptureSpan, MatchResult, MatchSearchReport, eval_luau_predicate, eval_luau_transform,
    find_matches, find_matches_with_hooks,
};
pub use self::rewrite::{RewriteRequest, build_edit_plan_for_file, render_rewrite};
pub use self::template::{CompiledTemplate, PatternNode, compile_template};
