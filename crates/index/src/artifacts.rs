//! Verified offline overlay merged into [`crate::WorkspaceIndex`].

pub mod freshness;
pub mod lookup;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::SystemTime,
};

use kiban_core::error::KibanError;

pub use self::{
    freshness::{
        ConfidenceVerification, FreshnessVerdict, StaleReason, UnverifiedHashPolicy,
        check_document_freshness,
    },
    lookup::{
        LookupDocument, LookupReference, LookupSymbol, LookupTableFile, read_lookup_table_file,
    },
};
use crate::{
    scip::{ScipDocument, extract_short_symbol_name, stream_scip_file},
    slab::fnv1a_64,
};

/// Source of symbol, ref, and subtype data for a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum EvidenceSource {
    /// Built only from Tree-sitter syntax trees.
    #[default]
    Structural,
    /// Built from a fresh `index.scip` file or lookup table.
    ScipArtifact,
}

/// Stale check notice for one doc in an offline artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleDocumentNotice {
    /// Artifact path that held the stale doc.
    pub artifact_path: String,
    /// Relative source path that failed the disk check.
    pub document_path: String,
    /// Why the doc failed the disk check.
    pub reason: StaleReason,
}

/// Verified offline symbols, refs, and subtypes for one file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FileArtifactOverlay {
    /// Source of data for this file (`EvidenceSource::ScipArtifact`).
    pub source: EvidenceSource,
    /// True when the doc passed hash checks or trusted rules and can lift
    /// dead-code scores.
    pub confidence_verified: bool,
    /// Symbols defined in this file (full IDs and short names).
    pub defined_symbols: BTreeSet<String>,
    /// Symbols referenced by this file (full IDs and short names).
    pub referenced_symbols: BTreeSet<String>,
    /// Supertypes implemented by types in this file.
    pub supertypes: BTreeSet<String>,
}

/// Limits and hash rules for reading offline artifacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreshnessOptions {
    /// Max byte size allowed for one artifact file.
    pub max_artifact_bytes: u64,
    /// Rule for hashless docs when lifting dead-code scores.
    pub unverified_hash_policy: UnverifiedHashPolicy,
}

/// Workspace overlay built from `index.scip` files and lookup tables.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ArtifactOverlay {
    /// Per-file overlay keyed by relative POSIX path.
    pub files: BTreeMap<String, FileArtifactOverlay>,
    /// 64-bit symbol hash to defining file paths.
    pub symbol_to_files: BTreeMap<u64, BTreeSet<String>>,
    /// 64-bit supertype hash to subtype file paths.
    pub subtype_to_files: BTreeMap<u64, BTreeSet<String>>,
    /// 64-bit symbol hash to referencing file paths.
    pub reference_to_files: BTreeMap<u64, BTreeSet<String>>,
    /// Exact `(subtype, supertype)` pairs from symbol edges.
    pub subtype_edges: Vec<(String, String)>,
    /// Exact `(from_file, symbol_id)` refs recorded from fresh docs.
    pub reference_edges: Vec<(String, String)>,
    /// Stale docs skipped by disk checks.
    pub stale_notices: Vec<StaleDocumentNotice>,
    /// Count of fresh docs merged into this overlay.
    pub fresh_documents: usize,
    /// Total occurrences merged from fresh docs.
    pub total_occurrences: usize,
    /// Total symbol records merged from fresh docs.
    pub total_symbols: usize,
}

impl ArtifactOverlay {
    /// Creates an empty overlay.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when no fresh documents or stale notices are recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.stale_notices.is_empty()
    }

    /// Returns the active [`EvidenceSource`] for `path`.
    #[must_use]
    pub fn evidence_source(&self, path: &str) -> EvidenceSource {
        self.files
            .get(path)
            .map_or(EvidenceSource::Structural, |entry| entry.source)
    }

    /// Returns `true` when `path` can lift dead-code scores.
    #[must_use]
    pub fn is_confidence_verified(&self, path: &str) -> bool {
        self.files
            .get(path)
            .is_some_and(|entry| entry.confidence_verified)
    }

    /// Returns paths defining `symbol_name` in this overlay.
    #[must_use]
    pub fn files_for_symbol(&self, symbol_name: &str) -> Vec<&str> {
        let hash = fnv1a_64(symbol_name.as_bytes());
        let Some(paths) = self.symbol_to_files.get(&hash) else {
            return Vec::new();
        };
        paths
            .iter()
            .filter(|path| {
                self.files
                    .get(path.as_str())
                    .is_some_and(|f| f.defined_symbols.contains(symbol_name))
            })
            .map(String::as_str)
            .collect()
    }

    /// Returns paths implementing `supertype_name` in this overlay.
    #[must_use]
    pub fn files_for_subtype(&self, supertype_name: &str) -> Vec<&str> {
        let hash = fnv1a_64(supertype_name.as_bytes());
        let Some(paths) = self.subtype_to_files.get(&hash) else {
            return Vec::new();
        };
        paths
            .iter()
            .filter(|path| {
                self.files
                    .get(path.as_str())
                    .is_some_and(|f| f.supertypes.contains(supertype_name))
            })
            .map(String::as_str)
            .collect()
    }

    /// Returns paths referencing `symbol_name` in this overlay.
    #[must_use]
    pub fn files_referencing_symbol(&self, symbol_name: &str) -> Vec<&str> {
        let hash = fnv1a_64(symbol_name.as_bytes());
        let Some(paths) = self.reference_to_files.get(&hash) else {
            return Vec::new();
        };
        paths
            .iter()
            .filter(|path| {
                self.files
                    .get(path.as_str())
                    .is_some_and(|f| f.referenced_symbols.contains(symbol_name))
            })
            .map(String::as_str)
            .collect()
    }

    /// Returns `true` when any fresh document in this overlay references
    /// `symbol_name` outside `defining_path` (or inside another occurrence).
    #[must_use]
    pub fn has_live_reference(&self, symbol_name: &str, defining_path: &str) -> bool {
        self.files_referencing_symbol(symbol_name)
            .into_iter()
            .any(|path| path != defining_path)
    }

    /// Merges another [`ArtifactOverlay`] into `self`.
    pub fn merge_from(&mut self, other: Self) {
        for (path, file) in other.files {
            let slot = self.files.entry(path).or_default();
            slot.source = EvidenceSource::ScipArtifact;
            slot.confidence_verified |= file.confidence_verified;
            slot.defined_symbols.extend(file.defined_symbols);
            slot.referenced_symbols.extend(file.referenced_symbols);
            slot.supertypes.extend(file.supertypes);
        }
        for (hash, paths) in other.symbol_to_files {
            self.symbol_to_files.entry(hash).or_default().extend(paths);
        }
        for (hash, paths) in other.subtype_to_files {
            self.subtype_to_files.entry(hash).or_default().extend(paths);
        }
        for (hash, paths) in other.reference_to_files {
            self.reference_to_files
                .entry(hash)
                .or_default()
                .extend(paths);
        }
        self.subtype_edges.extend(other.subtype_edges);
        if !other.reference_edges.is_empty() {
            self.reference_edges.extend(other.reference_edges);
            self.reference_edges.sort();
            self.reference_edges.dedup();
        }
        self.stale_notices.extend(other.stale_notices);
        self.fresh_documents += other.fresh_documents;
        self.total_occurrences += other.total_occurrences;
        self.total_symbols += other.total_symbols;
    }

    fn ingest_verified_document(
        &mut self,
        doc: &ScipDocument,
        verification: ConfidenceVerification,
    ) {
        let rel_path = normalize_rel_path(&doc.relative_path);
        let had_existing_file = self.files.contains_key(&rel_path);
        let entry = self.files.entry(rel_path.clone()).or_default();
        entry.source = EvidenceSource::ScipArtifact;
        entry.confidence_verified |= verification.is_verified();

        self.fresh_documents += 1;
        self.total_occurrences += doc.occurrences.len();
        self.total_symbols += doc.symbols.len();

        let mut seen_refs: BTreeSet<&str> = BTreeSet::new();
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() {
                continue;
            }
            if occ.is_definition() {
                let short = extract_short_symbol_name(&occ.symbol);
                record_symbol_keys(
                    &occ.symbol,
                    short,
                    &rel_path,
                    &mut entry.defined_symbols,
                    &mut self.symbol_to_files,
                );
            } else if seen_refs.insert(occ.symbol.as_str()) {
                let short = extract_short_symbol_name(&occ.symbol);
                record_symbol_keys(
                    &occ.symbol,
                    short,
                    &rel_path,
                    &mut entry.referenced_symbols,
                    &mut self.reference_to_files,
                );
                self.reference_edges
                    .push((rel_path.clone(), occ.symbol.clone()));
            }
        }
        if had_existing_file && !seen_refs.is_empty() {
            self.reference_edges.sort();
            self.reference_edges.dedup();
        }

        for sym in &doc.symbols {
            if sym.symbol.is_empty() {
                continue;
            }
            let short_sym = sym
                .display_name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| extract_short_symbol_name(&sym.symbol));
            record_symbol_keys(
                &sym.symbol,
                short_sym,
                &rel_path,
                &mut entry.defined_symbols,
                &mut self.symbol_to_files,
            );
            for rel in &sym.relationships {
                if rel.symbol.is_empty() {
                    continue;
                }
                if rel.flags.is_implementation() || rel.flags.is_type_definition() {
                    let short_sup = extract_short_symbol_name(&rel.symbol);
                    record_symbol_keys(
                        &rel.symbol,
                        short_sup,
                        &rel_path,
                        &mut entry.supertypes,
                        &mut self.subtype_to_files,
                    );
                    if !short_sym.is_empty() && !short_sup.is_empty() {
                        self.subtype_edges
                            .push((short_sym.to_owned(), short_sup.to_owned()));
                    }
                }
            }
        }
    }
}

/// Streams `artifact_path` (`index.scip`), checks each doc on disk, and merges
/// fresh docs into `overlay`.
///
/// # Errors
///
/// Fails with [`KibanError`] on size cap, read, or wire parse errors.
pub fn ingest_scip_into_overlay(
    repo_root: &Path,
    artifact_path: &Path,
    artifact_display: &str,
    opts: FreshnessOptions,
    overlay: &mut ArtifactOverlay,
) -> Result<(), KibanError> {
    let artifact_mtime = file_mtime(artifact_path);
    let _ = stream_scip_file(artifact_path, opts.max_artifact_bytes, |doc| {
        ingest_one_document(
            repo_root,
            artifact_display,
            artifact_mtime,
            opts,
            &doc,
            overlay,
        );
        Ok(())
    })?;
    Ok(())
}

/// Reads `artifact_path` (JSON lookup table), checks each doc on disk, and
/// merges fresh docs into `overlay`.
///
/// # Errors
///
/// Fails with [`KibanError`] on size cap, read, or JSON parse errors.
pub fn ingest_lookup_table_into_overlay(
    repo_root: &Path,
    artifact_path: &Path,
    artifact_display: &str,
    opts: FreshnessOptions,
    overlay: &mut ArtifactOverlay,
) -> Result<(), KibanError> {
    let artifact_mtime = file_mtime(artifact_path);
    let table = read_lookup_table_file(artifact_path, opts.max_artifact_bytes)?;
    for lookup_doc in table.documents {
        let doc = lookup_doc.into_scip_document()?;
        ingest_one_document(
            repo_root,
            artifact_display,
            artifact_mtime,
            opts,
            &doc,
            overlay,
        );
    }
    Ok(())
}

fn ingest_one_document(
    repo_root: &Path,
    artifact_display: &str,
    artifact_mtime: Option<SystemTime>,
    opts: FreshnessOptions,
    doc: &ScipDocument,
    overlay: &mut ArtifactOverlay,
) {
    if doc.relative_path.is_empty() {
        return;
    }
    match check_document_freshness(repo_root, doc, artifact_mtime, opts.unverified_hash_policy) {
        FreshnessVerdict::Fresh(verification) => {
            overlay.ingest_verified_document(doc, verification);
        }
        FreshnessVerdict::Stale(reason) => overlay.stale_notices.push(StaleDocumentNotice {
            artifact_path: artifact_display.to_owned(),
            document_path: normalize_rel_path(&doc.relative_path),
            reason,
        }),
    }
}

fn record_symbol_keys(
    canonical: &str,
    short: &str,
    rel_path: &str,
    local_set: &mut BTreeSet<String>,
    global_map: &mut BTreeMap<u64, BTreeSet<String>>,
) {
    local_set.insert(canonical.to_owned());
    global_map
        .entry(fnv1a_64(canonical.as_bytes()))
        .or_default()
        .insert(rel_path.to_owned());
    if !short.is_empty() && short != canonical {
        local_set.insert(short.to_owned());
        global_map
            .entry(fnv1a_64(short.as_bytes()))
            .or_default()
            .insert(rel_path.to_owned());
    }
}

fn normalize_rel_path(raw: &str) -> String {
    raw.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
}
