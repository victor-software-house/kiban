#![cfg_attr(docsrs, feature(doc_cfg))]
//! Multi-language clone checks for `kiban`.
//!
//! Each grammar defines a small [`LanguageProfile`].
//! [`extract_fragments`] builds five-space syntax tokens with prefix-sum
//! windows.
//! [`detect_duplicates`] groups Tier-1, Tier-2, and Tier-3 clones, ranks
//! shared copies, and checks baseline caps.

mod config;
mod extract;
mod index;
mod profile;
pub mod refactor;
pub mod spst;
pub mod tiers;

use std::collections::BTreeMap;

use kiban_core::diagnostic::Diagnostic;
use kiban_syntax::{Tree, dynamic::LoadedDynamicGrammar, lang::Language};

pub use self::{
    config::{
        CanonicalWeights, CanonicalWeightsPatch, DEFAULT_BOILERPLATE_Z_MAX, DEFAULT_ERROR_LINES,
        DEFAULT_ERROR_OCCURRENCES, DEFAULT_ERROR_TOKENS, DEFAULT_MAX_BUCKET_SIZE,
        DEFAULT_MAX_GAP_LINES, DEFAULT_MAX_GAP_STMTS, DEFAULT_MAX_UNIT_TOKENS,
        DEFAULT_MIN_GAP_SIMILARITY, DEFAULT_RNR_MIN, DEFAULT_TIER3_MIN_SIM, DEFAULT_UNCERTAIN_HIGH,
        DEFAULT_UNCERTAIN_LOW, DEFAULT_WARN_LINES, DEFAULT_WARN_OCCURRENCES, DEFAULT_WARN_TOKENS,
        DUPLICATES_RULE, DuplicateConfig, DuplicateConfigPatch, DuplicateOptions, IdentifierMode,
        LiteralMode, NoiseGuards, NoiseGuardsPatch, SpaceConfig, SpaceConfigPatch, TestScope,
    },
    extract::{extract_fragments, extract_fragments_for_dynamic},
    index::{
        CloneCluster, CloneIdentity, ClusterSite, SiteMetrics, detect_clone_clusters,
        detect_duplicates, detect_duplicates_with_fan_in,
    },
    profile::{LanguageProfile, profile_for},
};

/// Detects intra-file clones in one in-memory buffer for fast `kiban lsp`
/// updates during initial workspace warmup.
#[must_use]
pub fn detect_in_buffer(
    rel_path: &str,
    lang: Language,
    tree: &Tree,
    source: &[u8],
    config: &DuplicateConfig,
) -> Vec<Diagnostic> {
    let fragments = extract_fragments(rel_path, lang, tree, source, config);
    if fragments.is_empty() {
        return Vec::new();
    }
    let files = [(rel_path, fragments.as_slice())];
    detect_duplicates(&files, config, &BTreeMap::new())
}

/// Detects intra-file clones in one in-memory buffer backed by a dynamically
/// loaded Tree-sitter grammar.
#[must_use]
pub fn detect_in_buffer_for_dynamic(
    rel_path: &str,
    grammar: &LoadedDynamicGrammar,
    tree: &Tree,
    source: &[u8],
    config: &DuplicateConfig,
) -> Vec<Diagnostic> {
    let fragments = extract_fragments_for_dynamic(rel_path, grammar, tree, source, config);
    if fragments.is_empty() {
        return Vec::new();
    }
    let files = [(rel_path, fragments.as_slice())];
    detect_duplicates(&files, config, &BTreeMap::new())
}
