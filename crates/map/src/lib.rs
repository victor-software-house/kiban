#![cfg_attr(docsrs, feature(doc_cfg))]
//! Repo maps, symbol clash checks, and preflight gates over
//! [`kiban_index::WorkspaceIndex`].

pub mod collisions;
pub mod config;
pub mod graph;
pub mod preflight;
pub mod render;

pub use self::collisions::{
    SymbolClash, SymbolClashCandidate, find_all_clashes, find_clashes_for_query,
    split_identifier_stems,
};
pub use self::config::{
    CollisionConfig, DeclaredBoundaryRule, MapConfig, PreflightConfig, RankWeights,
    TokenCounterMode,
};
pub use self::graph::{
    BlastRadiusReport, CsrGraph, RankedFile, ReferenceGraph, file_module_key,
    personalized_pagerank, suggest_hoist_module,
};
pub use self::preflight::{
    BoundaryWarning, CacheWarmth, PreflightQuery, PreflightReport, SnippetCloneMatch,
    render_preflight_text, run_preflight,
};
pub use self::render::{
    FileSkeleton, HotspotEntry, MapQuery, MapReport, MapView, build_map_report, count_tokens,
    render_map_text,
};
