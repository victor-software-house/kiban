#![cfg_attr(docsrs, feature(doc_cfg))]
//! Config-free workspace index, dual early-cutoff hashes, and six-layer search
//! slab.
//!
//! `kiban-index` extracts one config-free [`FileIndexEntry`] per parsed source
//! file. Switching profiles or rule severities reuses cached entries without
//! re-parsing.

pub mod artifacts;
pub mod entry;
pub mod ignore_cache;
pub mod scip;
pub mod slab;
pub mod tables;

use std::collections::BTreeMap;

use kiban_syntax::lang::Language;
use serde::{Deserialize, Serialize};

pub use self::{
    artifacts::{
        ArtifactOverlay, ConfidenceVerification, EvidenceSource, FileArtifactOverlay,
        FreshnessOptions, FreshnessVerdict, LookupDocument, LookupReference, LookupSymbol,
        LookupTableFile, StaleDocumentNotice, StaleReason, UnverifiedHashPolicy,
        check_document_freshness, ingest_lookup_table_into_overlay, ingest_scip_into_overlay,
        read_lookup_table_file,
    },
    entry::{FileIndexEntry, IndexedSymbol, NodeKindsBitset, SymbolRole, extract_file_entry},
    ignore_cache::{
        CachedIgnoreFrame, IgnoreFrameCache, IgnoreFrameKey, ROOT_PARENT_HASH, compute_chain_hash,
        folder_depth, is_same_or_descendant, normalize_folder_path, parent_folder,
    },
    scip::{
        RelationshipFlags, ScipDocument, ScipIndex, ScipOccurrence, ScipRange, ScipRelationship,
        ScipStreamStats, ScipSymbol, extract_short_symbol_name, read_scip_file, read_scip_reader,
        stream_scip_file,
    },
    slab::{SearchSlab, SlabConfig},
    tables::{UpsertDelta, WorkspaceIndex, default_index_file},
};

/// Tunable indexing settings overriding built-in defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexConfig {
    /// Minimum hash-valley n-gram length (default `3`).
    pub min_ngram_len: usize,
    /// Maximum query n-gram length (default `16`).
    pub max_query_ngram_len: usize,
    /// Optional per-language statement container overrides.
    #[serde(default)]
    pub statement_containers: BTreeMap<Language, Vec<String>>,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            min_ngram_len: 3,
            max_query_ngram_len: 16,
            statement_containers: BTreeMap::new(),
        }
    }
}

impl IndexConfig {
    /// Returns the slab n-gram bounds derived from this config.
    #[must_use]
    pub const fn slab_config(&self) -> SlabConfig {
        SlabConfig {
            min_ngram_len: self.min_ngram_len,
            max_query_ngram_len: self.max_query_ngram_len,
        }
    }

    /// Returns whether `node_name` is a statement container for `lang`.
    #[must_use]
    pub fn is_statement_container(&self, lang: Language, node_name: &str) -> bool {
        if let Some(custom) = self.statement_containers.get(&lang) {
            return custom.iter().any(|entry| entry == node_name);
        }
        lang.default_statement_containers().contains(&node_name)
    }
}
