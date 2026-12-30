//! Bounded git log co-change miner, disk cache, and missing-partner checks.

mod mine;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use blake3::Hasher;
use bok::Builder;
use globset::{Glob, GlobMatcher};
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    plan::{AuditLevel, CoChangeAllowPair, CoChangeConfig, EvidenceStatus, HistoryConfig},
};
use serde::{Deserialize, Serialize};

pub use self::mine::parse_git_log_stream;
use self::mine::{
    MineOutcome, detect_repo_depth, load_cached_map, mine_git_history, resolve_head_sha,
    save_cached_map,
};
use super::{CO_CHANGE_RULE_ID, SHALLOW_HISTORY_RULE_ID};
use crate::line_span;

const CACHE_SCHEMA_VERSION: u32 = 1;
const CONFIDENCE_EPSILON: f64 = 1e-12;

/// Source of the co-change pair map used in an audit run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoChangeSource {
    /// Co-change guard was disabled or not in diff mode.
    #[default]
    Skipped,
    /// Mined fresh from bounded local `git log`.
    Mined,
    /// Loaded from `.kiban/cache/cochange-<hash>.bin` without running
    /// `git log`.
    CacheHit,
}

/// Support count and decay-weighted sum for one file across mined commits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileCoChangeStat {
    /// Unweighted number of kept commits touching this file.
    pub count: usize,
    /// Decay-weighted commit sum for this file.
    pub weight: f64,
}

/// Support count, decay weight, and sample commits for one unordered file pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairCoChangeStat {
    /// Lexicographically smaller repository-relative path.
    pub a: String,
    /// Lexicographically larger repository-relative path.
    pub b: String,
    /// Unweighted number of kept commits touching both files.
    pub count: usize,
    /// Decay-weighted shared commit sum.
    pub weight: f64,
    /// Up to three recent commit SHAs touching both files.
    pub sample_commits: Vec<String>,
}

/// Sparse file-pair co-change map mined from bounded local git history.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoChangeMap {
    /// `HEAD` commit hash this map was mined at.
    pub head_sha: String,
    /// BLAKE3 digest of mining-relevant configuration.
    pub config_hash: String,
    /// True when git reported a shallow clone at mining time.
    pub is_shallow: bool,
    /// Total non-merge commits observed before bulk-commit filtering.
    pub total_commits_seen: usize,
    /// Commits kept after skipping commits exceeding `max_files_per_commit`.
    pub kept_commits: usize,
    /// Per-file commit support and decay weight.
    pub files: BTreeMap<String, FileCoChangeStat>,
    /// Unordered file pairs (`a < b`) with co-change counts and sample SHAs.
    pub pairs: Vec<PairCoChangeStat>,
}

/// Result of evaluating co-change partner checks and shallow-history coverage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Builder)]
pub struct CoChangeOutcome {
    /// Missing-partner and shallow-history diagnostics.
    pub diagnostics: Vec<Diagnostic>,
    /// Evidence status (`Complete` or `DegradedHistory`).
    pub evidence_status: EvidenceStatus,
    /// Whether the map came from cache or fresh mining.
    pub source: CoChangeSource,
    /// Observed non-merge commit count inside the configured window.
    pub observed_commits: usize,
    /// True when git reported a shallow repository.
    pub is_shallow: bool,
}

struct CompiledAllowPair {
    a: GlobMatcher,
    b: GlobMatcher,
}

/// Computes the deterministic BLAKE3 digest of mining-relevant co-change
/// settings.
#[must_use]
pub fn compute_config_hash(config: &CoChangeConfig, repo_ignore_patterns: &[String]) -> String {
    let mut hasher = Hasher::new();
    hasher.update(&config.window_commits.to_le_bytes());
    hasher.update(&config.min_history_commits.to_le_bytes());
    hasher.update(&config.max_files_per_commit.to_le_bytes());
    match config.decay_half_life_commits {
        Some(hl) => {
            hasher.update(b"decay:1:");
            hasher.update(&hl.to_le_bytes());
        }
        None => {
            hasher.update(b"decay:0");
        }
    }
    hasher.update(b"\0ignore_paths\0");
    for pat in &config.ignore_paths {
        hasher.update(pat.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"\0repo_ignore\0");
    for pat in repo_ignore_patterns {
        hasher.update(pat.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

/// Returns the `.kiban/cache/cochange-<hash>.bin` path keyed by `(HEAD_hash,
/// config_hash)`.
#[must_use]
pub fn cache_path_for(repo_root: &Path, head_sha: &str, config_hash: &str) -> PathBuf {
    let mut hasher = Hasher::new();
    hasher.update(&CACHE_SCHEMA_VERSION.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(head_sha.as_bytes());
    hasher.update(b"\0");
    hasher.update(config_hash.as_bytes());
    let hex = hasher.finalize().to_hex();
    let short: String = hex.as_str().chars().take(16).collect();
    repo_root
        .join(".kiban")
        .join("cache")
        .join(format!("cochange-{short}.bin"))
}

/// Loads a cached [`CoChangeMap`] for `(HEAD, config_hash)` or mines bounded
/// local `git log` history in one streaming pass and persists the cache.
#[must_use]
pub fn load_or_mine_cochange_map(
    repo_root: &Path,
    config: &CoChangeConfig,
    repo_ignore_patterns: &[String],
) -> (CoChangeMap, CoChangeSource) {
    let config_hash = compute_config_hash(config, repo_ignore_patterns);
    let depth = detect_repo_depth(repo_root);
    let Some(head_sha) = resolve_head_sha(repo_root) else {
        return (
            CoChangeMap {
                head_sha: String::new(),
                config_hash,
                is_shallow: depth.is_shallow(),
                ..CoChangeMap::default()
            },
            CoChangeSource::Mined,
        );
    };

    let cache_path = cache_path_for(repo_root, &head_sha, &config_hash);
    load_cached_map(&cache_path, &head_sha, &config_hash, depth).map_or_else(
        || {
            let (map, mine_ok) = mine_git_history(
                repo_root,
                &head_sha,
                &config_hash,
                depth,
                config,
                repo_ignore_patterns,
            );
            if mine_ok == MineOutcome::Complete {
                save_cached_map(&cache_path, &map);
            }
            (map, CoChangeSource::Mined)
        },
        |cached| (cached, CoChangeSource::CacheHit),
    )
}

/// Evaluates shallow-history coverage and missing co-change partner alerts for
/// `changed_paths`.
#[must_use]
pub fn evaluate_cochange(
    repo_root: &Path,
    config: &HistoryConfig,
    changed_paths: &[String],
    repo_ignore_patterns: &[String],
) -> CoChangeOutcome {
    let (map, source) =
        load_or_mine_cochange_map(repo_root, &config.co_change, repo_ignore_patterns);
    let mut diagnostics = Vec::new();

    let required_commits = config
        .co_change
        .min_history_commits
        .min(config.co_change.window_commits);
    let degraded = map.is_shallow || map.total_commits_seen < required_commits;
    let evidence_status = if degraded {
        if config.on_shallow_history != AuditLevel::Ignore {
            let reason_prefix =
                if map.is_shallow { "shallow git clone" } else { "short git history" };
            diagnostics.push(Diagnostic { rule_id: SHALLOW_HISTORY_RULE_ID.to_owned(),
            path: ".git".to_owned(),
            span: line_span(1),
            severity: config.on_shallow_history.to_severity(),
            message: format!(
                "{reason_prefix} ({} commit(s) observed, required={required_commits}); co-change coverage is degraded",
                map.total_commits_seen
            ),
            note: Some(
                "fetch full history (for example `git fetch --unshallow`) or tune history.co_change.min_history_commits"
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(), rich_message: None, rich_note: None });
        }
        EvidenceStatus::DegradedHistory
    } else {
        EvidenceStatus::Complete
    };

    if config.co_change.severity != AuditLevel::Ignore && !changed_paths.is_empty() {
        diagnostics.extend(find_missing_partners(
            repo_root,
            &map,
            &config.co_change,
            changed_paths,
        ));
    }

    let builder = CoChangeOutcome::builder()
        .diagnostics(diagnostics)
        .evidence_status(evidence_status)
        .source(source)
        .observed_commits(map.total_commits_seen);
    if map.is_shallow { builder.is_shallow().build() } else { builder.build() }
}

fn find_missing_partners(
    repo_root: &Path,
    map: &CoChangeMap,
    config: &CoChangeConfig,
    changed_paths: &[String],
) -> Vec<Diagnostic> {
    let changed_set: BTreeSet<String> =
        changed_paths.iter().map(|p| p.replace('\\', "/")).collect();
    let allow_matchers = compile_allow_pairs(&config.allow_pairs);

    let mut adjacency: BTreeMap<&str, Vec<(&str, &PairCoChangeStat)>> = BTreeMap::new();
    for pair in &map.pairs {
        adjacency
            .entry(pair.a.as_str())
            .or_default()
            .push((pair.b.as_str(), pair));
        adjacency
            .entry(pair.b.as_str())
            .or_default()
            .push((pair.a.as_str(), pair));
    }

    let mut diagnostics = Vec::new();
    for edited in &changed_set {
        let Some(file_stat) = map.files.get(edited.as_str()) else {
            continue;
        };
        if file_stat.weight <= 0.0 || file_stat.count == 0 {
            continue;
        }
        let Some(neighbors) = adjacency.get(edited.as_str()) else {
            continue;
        };
        let mut sorted_neighbors = neighbors.clone();
        sorted_neighbors.sort_by_key(|(lhs, _)| *lhs);

        for (partner, pair) in sorted_neighbors {
            if changed_set.contains(partner) {
                continue;
            }
            if !repo_root.join(partner).is_file() {
                continue;
            }
            if is_pair_allowed(edited, partner, &allow_matchers) {
                continue;
            }
            if pair.count < config.min_co_change_count {
                continue;
            }
            let confidence = (pair.weight / file_stat.weight).clamp(0.0, 1.0);
            if confidence + CONFIDENCE_EPSILON < config.min_confidence {
                continue;
            }
            let pct = (confidence * 100.0).round();
            let samples = if pair.sample_commits.is_empty() {
                "none".to_owned()
            } else {
                pair.sample_commits.join(", ")
            };
            diagnostics.push(Diagnostic { rule_id: CO_CHANGE_RULE_ID.to_owned(),
            path: edited.clone(),
            span: line_span(1),
            severity: config.severity.to_severity(),
            message: format!(
                "edited `{edited}` without co-change partner `{partner}` ({}/{} commits, {pct:.0}%)",
                pair.count, file_stat.count
            ),
            note: Some(format!(
                "sample commits: {samples}; add to history.co_change.allow_pairs if unrelated"
            )),
            fix: None,
            related: vec![RelatedLocation {
                path: partner.to_owned(),
                span: line_span(1),
                message: format!(
                    "co-changed in {}/{} commits ({pct:.0}%)",
                    pair.count, file_stat.count
                ),
            }], rich_message: None, rich_note: None });
        }
    }

    diagnostics
}

fn compile_allow_pairs(pairs: &[CoChangeAllowPair]) -> Vec<CompiledAllowPair> {
    pairs
        .iter()
        .filter_map(|pair| {
            let a = Glob::new(&pair.a).ok()?.compile_matcher();
            let b = Glob::new(&pair.b).ok()?.compile_matcher();
            Some(CompiledAllowPair { a, b })
        })
        .collect()
}

fn is_pair_allowed(a: &str, b: &str, allow_matchers: &[CompiledAllowPair]) -> bool {
    allow_matchers.iter().any(|pair| {
        (pair.a.is_match(a) && pair.b.is_match(b)) || (pair.a.is_match(b) && pair.b.is_match(a))
    })
}
