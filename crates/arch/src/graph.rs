//! Compressed sparse row (CSR) polyglot module graph with `stub_hash` caching.

mod auto_import;
mod exports;
mod imports;
mod resolve;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use bok::Builder;
use kiban_core::plan::EvidenceStatus;
use kiban_index::FileIndexEntry;
use kiban_syntax::{Parser, lang::Language};
use serde::{Deserialize, Serialize};

pub use self::auto_import::{
    AutoImportRankResult, CanonicalExportIndex, CanonicalSymbolGroup, ExportCandidate,
    RankedImportCandidate, SccReachability, compute_import_specifier, rank_auto_imports,
};
use self::{
    imports::extract_raw_imports_from_source,
    resolve::{
        CrateMeta, add_cargo_manifest_edges_with, build_dir_index, discover_cargo_crates_with,
        expand_rust_group_specifiers, module_key_for_path, owner_for_path,
        resolve_or_create_target,
    },
};

/// Role of a node in the workspace module graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleRole {
    /// Exported workspace source module.
    Public,
    /// Internal workspace source module.
    Internal,
    /// Test module or fixture.
    Test,
    /// External third-party package or crate node.
    External,
}

/// One node in the workspace module graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Builder)]
pub struct ModuleNode {
    /// Dense node index (`0..node_count`).
    pub id: usize,
    /// Repository-relative path (or `ext:<name>` for third-party deps).
    pub path: String,
    /// Normalized module key used by rules and the matrix.
    pub module_key: String,
    /// Owning crate or package name.
    pub owner: String,
    /// Visibility and test role.
    pub role: ModuleRole,
    /// True when the file parsed without Tree-sitter syntax errors.
    pub parse_healthy: bool,
    /// Stub hash copied from `FileIndexEntry` for incremental reuse.
    pub stub_hash: [u8; 32],
}

/// One directed dependency edge between two [`ModuleNode`] entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleEdge {
    /// Source node ID.
    pub from: usize,
    /// Target node ID.
    pub to: usize,
    /// Raw import specifier string.
    pub raw_specifier: String,
    /// 1-based line number of the import statement (0 for manifest edges).
    pub line: usize,
    /// True when resolved via a barrel `export *` re-export chain.
    pub is_indirect: bool,
    /// True when originating from `[dev-dependencies]` or test code.
    pub is_dev: bool,
}

/// Evidence-coverage report separating presence and absence soundness.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSummary {
    /// Total indexed files processed.
    pub parsed_files: usize,
    /// Files containing Tree-sitter syntax errors.
    pub parse_errors: Vec<String>,
    /// Files containing unresolved dynamic `import(...)` or `require(...)`.
    pub unresolved_dynamic_imports: Vec<String>,
    /// Absence-based checks whose soundness dropped due to incomplete evidence.
    pub degraded_checks: Vec<String>,
    /// Coverage state for parse health and git history.
    #[serde(default)]
    pub status: EvidenceStatus,
    /// Configured offline artifacts whose documents were stale against disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_artifacts: Vec<String>,
    /// Configured offline artifact paths or globs that matched no files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_artifacts: Vec<String>,
}

impl EvidenceSummary {
    /// Returns `true` when parse errors, dynamic imports, shallow git history,
    /// or stale/missing offline artifacts degraded evidence.
    #[must_use]
    pub fn is_degraded(&self) -> bool {
        !self.parse_errors.is_empty()
            || !self.unresolved_dynamic_imports.is_empty()
            || !self.degraded_checks.is_empty()
            || self.status != EvidenceStatus::Complete
            || !self.stale_artifacts.is_empty()
            || !self.missing_artifacts.is_empty()
    }
}

#[derive(Debug, Clone)]
struct CachedStubEntry {
    content_hash: [u8; 32],
    parse_healthy: bool,
    imports: Vec<RawImport>,
}

/// Incremental per-file raw-import and parse-health cache keyed by `(path,
/// content_hash)`.
#[derive(Debug, Clone, Default)]
pub struct StubEdgeCache {
    entries: BTreeMap<String, CachedStubEntry>,
}

impl StubEdgeCache {
    /// Drops any cached import entry for `path`.
    pub fn invalidate(&mut self, path: &str) {
        self.entries.remove(path);
    }
}

/// Raw import extracted from one file before cross-file target resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawImport {
    /// Raw module or path specifier.
    pub specifier: String,
    /// 1-based source line number.
    pub line: usize,
    /// True for `export * from "..."` barrel edges.
    pub is_barrel_reexport: bool,
    /// True when dynamic expression prevented static resolution.
    pub is_dynamic: bool,
}

/// Directed CSR module graph built from [`FileIndexEntry`] records and
/// workspace `Cargo.toml` manifests.
#[derive(Debug, Clone, Default)]
pub struct ModuleGraph {
    /// Dense node table.
    pub nodes: Vec<ModuleNode>,
    /// All directed edges in deterministic order.
    pub edges: Vec<ModuleEdge>,
    /// Forward CSR row offsets (`len == nodes.len() + 1`).
    pub row_offsets: Vec<usize>,
    /// Forward CSR target node IDs.
    pub col_targets: Vec<usize>,
    /// Reverse CSR row offsets (`len == nodes.len() + 1`).
    pub rev_row_offsets: Vec<usize>,
    /// Reverse CSR source node IDs.
    pub rev_col_sources: Vec<usize>,
    /// Evidence coverage report.
    pub evidence: EvidenceSummary,
    path_to_id: BTreeMap<String, usize>,
}

enum SourceStore<'a> {
    Disk(&'a Path),
    Overlay {
        root: &'a Path,
        overrides: &'a BTreeMap<String, String>,
    },
    Memory(&'a BTreeMap<String, String>),
}

impl SourceStore<'_> {
    fn read_to_string(&self, rel: &str) -> Option<String> {
        match self {
            Self::Disk(root) => fs::read_to_string(root.join(rel)).ok(),
            Self::Overlay { root, overrides } => overrides
                .get(rel)
                .cloned()
                .or_else(|| fs::read_to_string(root.join(rel)).ok()),
            Self::Memory(map) => map.get(rel).cloned(),
        }
    }
}

impl ModuleGraph {
    /// Builds a [`ModuleGraph`] from `entries`, reusing cached raw imports and
    /// parse-health results for files whose `content_hash` did not change.
    #[must_use]
    pub fn build(repo_root: &Path, entries: &[FileIndexEntry], cache: &mut StubEdgeCache) -> Self {
        Self::build_with_store(&SourceStore::Disk(repo_root), entries, cache)
    }

    /// Builds a [`ModuleGraph`] preferring in-memory `overrides` for open
    /// buffers before reading closed files from `repo_root`.
    #[must_use]
    pub fn build_with_overrides(
        repo_root: &Path,
        entries: &[FileIndexEntry],
        overrides: &BTreeMap<String, String>,
        cache: &mut StubEdgeCache,
    ) -> Self {
        Self::build_with_store(
            &SourceStore::Overlay {
                root: repo_root,
                overrides,
            },
            entries,
            cache,
        )
    }

    /// Builds a [`ModuleGraph`] entirely from in-memory `sources` (for example,
    /// blobs streamed from `git cat-file --batch`) without writing to disk.
    #[must_use]
    pub fn build_from_sources(
        sources: &BTreeMap<String, String>,
        entries: &[FileIndexEntry],
        cache: &mut StubEdgeCache,
    ) -> Self {
        Self::build_with_store(&SourceStore::Memory(sources), entries, cache)
    }

    fn build_with_store(
        store: &SourceStore<'_>,
        entries: &[FileIndexEntry],
        cache: &mut StubEdgeCache,
    ) -> Self {
        let mut sorted: Vec<&FileIndexEntry> = entries.iter().collect();
        sorted.sort_by(|a, b| a.path.cmp(&b.path));

        let entry_paths: Vec<&str> = sorted.iter().map(|e| e.path.as_str()).collect();
        let crate_owners =
            discover_cargo_crates_with(&entry_paths, &|rel| store.read_to_string(rel));
        let mut nodes = Vec::with_capacity(sorted.len());
        let mut path_to_id = BTreeMap::new();
        let mut raw_by_id: Vec<Vec<RawImport>> = Vec::with_capacity(sorted.len());
        let mut evidence = EvidenceSummary {
            parsed_files: sorted.len(),
            ..EvidenceSummary::default()
        };

        for entry in &sorted {
            let id = nodes.len();
            let owner = owner_for_path(&entry.path, &crate_owners);
            let module_key = module_key_for_path(&entry.path, &owner);
            let role = classify_role(&entry.path, entry);

            let (parse_healthy, raws) = match cache.entries.get(&entry.path) {
                Some(cached) if cached.content_hash == entry.content_hash => {
                    (cached.parse_healthy, cached.imports.clone())
                }
                _ => {
                    let source = store.read_to_string(&entry.path);
                    let healthy = !entry.node_ids.is_empty()
                        && source.as_deref().is_none_or(|src| {
                            entry.lang.as_builtin().is_none_or(|builtin| {
                                check_source_parse_health(src.as_bytes(), builtin)
                            })
                        });
                    let extracted =
                        extract_raw_imports_from_source(source.as_deref().unwrap_or(""), entry);
                    if source.as_deref().is_some_and(|src| {
                        blake3::hash(src.as_bytes()).as_bytes() == &entry.content_hash
                    }) {
                        cache.entries.insert(
                            entry.path.clone(),
                            CachedStubEntry {
                                content_hash: entry.content_hash,
                                parse_healthy: healthy,
                                imports: extracted.clone(),
                            },
                        );
                    }
                    (healthy, extracted)
                }
            };

            if !parse_healthy {
                evidence.parse_errors.push(entry.path.clone());
                evidence.status = EvidenceStatus::DegradedStatic;
            }
            if raws.iter().any(|r| r.is_dynamic) {
                evidence.unresolved_dynamic_imports.push(entry.path.clone());
                evidence.status = EvidenceStatus::DegradedStatic;
            }
            path_to_id.insert(entry.path.clone(), id);
            let builder = ModuleNode::builder()
                .id(id)
                .path(entry.path.as_str())
                .module_key(module_key)
                .owner(owner)
                .role(role)
                .stub_hash(entry.stub_hash);
            nodes.push(if parse_healthy {
                builder.parse_healthy().build()
            } else {
                builder.build()
            });
            raw_by_id.push(raws);
        }

        let dir_index = build_dir_index(&nodes, &|rel| store.read_to_string(rel));

        // Resolve direct imports and barrel `export *` edges.
        let (mut edges, barrel_targets) = resolve_direct_edges(
            &raw_by_id,
            &crate_owners,
            &dir_index,
            &mut nodes,
            &mut path_to_id,
        );

        // Cycle-safe walk of `export *` barrels to record indirect edges.
        expand_barrel_reexports(&barrel_targets, &mut edges);

        // Add Cargo.toml crate dependency edges between workspace crates.
        add_cargo_manifest_edges_with(
            &|rel| store.read_to_string(rel),
            &crate_owners,
            &mut nodes,
            &mut path_to_id,
            &mut edges,
        );

        sort_and_dedup_edges(&mut edges);

        let (row_offsets, col_targets, rev_row_offsets, rev_col_sources) =
            build_csr(nodes.len(), &edges);

        Self {
            nodes,
            edges,
            row_offsets,
            col_targets,
            rev_row_offsets,
            rev_col_sources,
            evidence,
            path_to_id,
        }
    }

    /// Outgoing neighbors of `node_id`.
    #[must_use]
    pub fn neighbors(&self, node_id: usize) -> &[usize] {
        let start = self.row_offsets.get(node_id).copied().unwrap_or(0);
        let end = self.row_offsets.get(node_id + 1).copied().unwrap_or(start);
        self.col_targets.get(start..end).unwrap_or(&[])
    }

    /// Incoming neighbors of `node_id`.
    #[must_use]
    pub fn rev_neighbors(&self, node_id: usize) -> &[usize] {
        let start = self.rev_row_offsets.get(node_id).copied().unwrap_or(0);
        let end = self
            .rev_row_offsets
            .get(node_id + 1)
            .copied()
            .unwrap_or(start);
        self.rev_col_sources.get(start..end).unwrap_or(&[])
    }

    /// Looks up a node ID by path.
    #[must_use]
    pub fn id_for_path(&self, path: &str) -> Option<usize> {
        self.path_to_id.get(path).copied()
    }

    /// Iterates over non-dev edges between internal workspace modules.
    pub fn internal_prod_edges(
        &self,
    ) -> impl Iterator<Item = (&ModuleEdge, &ModuleNode, &ModuleNode)> {
        self.edges.iter().filter_map(|edge| {
            if edge.is_dev {
                return None;
            }
            let src = self.nodes.get(edge.from)?;
            let dst = self.nodes.get(edge.to)?;
            (src.role != ModuleRole::External && dst.role != ModuleRole::External)
                .then_some((edge, src, dst))
        })
    }

    #[cfg(test)]
    pub(crate) fn from_parts(nodes: Vec<ModuleNode>, edges: Vec<ModuleEdge>) -> Self {
        let mut path_to_id = BTreeMap::new();
        for node in &nodes {
            path_to_id.insert(node.path.clone(), node.id);
        }
        let (row_offsets, col_targets, rev_row_offsets, rev_col_sources) =
            build_csr(nodes.len(), &edges);
        Self {
            nodes,
            edges,
            row_offsets,
            col_targets,
            rev_row_offsets,
            rev_col_sources,
            evidence: EvidenceSummary::default(),
            path_to_id,
        }
    }

    /// Computes Martin afferent coupling (`Ca`), efferent coupling (`Ce`), and
    /// Instability (`I = Ce / (Ca + Ce)`) for `node_id`.
    #[must_use]
    pub fn martin_metrics(&self, node_id: usize) -> (usize, usize, f64) {
        let ca = self.rev_neighbors(node_id).len();
        let ce = self.neighbors(node_id).len();
        let total = ca + ce;
        let instability = if total == 0 { 0.0 } else { usize_to_f64(ce) / usize_to_f64(total) };
        (ca, ce, instability)
    }
}

fn resolve_direct_edges(
    raw_by_id: &[Vec<RawImport>],
    crate_owners: &[CrateMeta],
    dir_index: &BTreeMap<String, usize>,
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
) -> (Vec<ModuleEdge>, BTreeMap<usize, Vec<usize>>) {
    let mut edges = Vec::new();
    let mut barrel_targets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();

    for (src_id, raws) in raw_by_id.iter().enumerate() {
        let Some(src_node) = nodes.get(src_id).cloned() else {
            continue;
        };
        let is_dev = src_node.role == ModuleRole::Test;
        for raw in raws {
            if raw.is_dynamic {
                continue;
            }
            for expanded in expand_rust_group_specifiers(&raw.specifier) {
                let Some(target_id) = resolve_or_create_target(
                    &src_node,
                    &expanded,
                    crate_owners,
                    dir_index,
                    nodes,
                    path_to_id,
                ) else {
                    continue;
                };
                if target_id == src_id {
                    continue;
                }
                if raw.is_barrel_reexport {
                    barrel_targets.entry(src_id).or_default().push(target_id);
                }
                edges.push(ModuleEdge {
                    from: src_id,
                    to: target_id,
                    raw_specifier: expanded,
                    line: raw.line,
                    is_indirect: false,
                    is_dev,
                });
            }
        }
    }
    (edges, barrel_targets)
}

fn expand_barrel_reexports(
    barrel_targets: &BTreeMap<usize, Vec<usize>>,
    edges: &mut Vec<ModuleEdge>,
) {
    let direct_len = edges.len();
    let mut indirect_edges = Vec::new();
    for edge in edges.get(..direct_len).unwrap_or(&[]) {
        if !barrel_targets.contains_key(&edge.to) {
            continue;
        }
        let mut visited = BTreeSet::new();
        let mut stack = vec![edge.to];
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            if let Some(nexts) = barrel_targets.get(&cur) {
                for &nxt in nexts {
                    if nxt != edge.from && nxt != edge.to {
                        indirect_edges.push(ModuleEdge {
                            to: nxt,
                            is_indirect: true,
                            ..edge.clone()
                        });
                    }
                    if !visited.contains(&nxt) {
                        stack.push(nxt);
                    }
                }
            }
        }
    }
    edges.extend(indirect_edges);
}

fn usize_to_f64(n: usize) -> f64 {
    let clamped = u32::try_from(n).unwrap_or(u32::MAX);
    f64::from(clamped)
}

fn sort_and_dedup_edges(edges: &mut Vec<ModuleEdge>) {
    edges.sort_by(|a, b| {
        a.from
            .cmp(&b.from)
            .then_with(|| a.to.cmp(&b.to))
            .then_with(|| a.is_indirect.cmp(&b.is_indirect))
            .then_with(|| a.line.cmp(&b.line))
    });
    edges.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.is_indirect == b.is_indirect);
}

fn build_csr(
    node_count: usize,
    edges: &[ModuleEdge],
) -> (Vec<usize>, Vec<usize>, Vec<usize>, Vec<usize>) {
    let mut out_deg = vec![0usize; node_count];
    let mut in_deg = vec![0usize; node_count];
    for edge in edges {
        if let Some(d) = out_deg.get_mut(edge.from) {
            *d += 1;
        }
        if let Some(d) = in_deg.get_mut(edge.to) {
            *d += 1;
        }
    }

    let mut row_offsets = Vec::with_capacity(node_count + 1);
    let mut rev_row_offsets = Vec::with_capacity(node_count + 1);
    let mut acc = 0usize;
    let mut rev_acc = 0usize;
    row_offsets.push(0);
    rev_row_offsets.push(0);
    for idx in 0..node_count {
        acc += out_deg.get(idx).copied().unwrap_or(0);
        rev_acc += in_deg.get(idx).copied().unwrap_or(0);
        row_offsets.push(acc);
        rev_row_offsets.push(rev_acc);
    }

    let mut col_targets = vec![0usize; acc];
    let mut rev_col_sources = vec![0usize; rev_acc];
    let mut out_pos = row_offsets.clone();
    let mut in_pos = rev_row_offsets.clone();

    for edge in edges {
        if let Some(pos) = out_pos.get_mut(edge.from) {
            if let Some(slot) = col_targets.get_mut(*pos) {
                *slot = edge.to;
            }
            *pos += 1;
        }
        if let Some(pos) = in_pos.get_mut(edge.to) {
            if let Some(slot) = rev_col_sources.get_mut(*pos) {
                *slot = edge.from;
            }
            *pos += 1;
        }
    }

    (row_offsets, col_targets, rev_row_offsets, rev_col_sources)
}

fn classify_role(path: &str, entry: &FileIndexEntry) -> ModuleRole {
    let lower = path.to_ascii_lowercase();
    if lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with("/tests.rs")
    {
        return ModuleRole::Test;
    }
    if entry.symbols.iter().any(|sym| sym.is_public)
        || path.ends_with("/lib.rs")
        || path.ends_with("/mod.rs")
        || path.ends_with("/index.ts")
        || path.ends_with("/index.tsx")
    {
        ModuleRole::Public
    } else {
        ModuleRole::Internal
    }
}

fn check_source_parse_health(bytes: &[u8], lang: Language) -> bool {
    let mut parser = Parser::new();
    lang.try_grammar()
        .filter(|grammar| parser.set_language(grammar).is_ok())
        .is_none_or(|_| {
            parser
                .parse(bytes, None)
                .is_some_and(|tree| !tree.root_node().has_error())
        })
}
