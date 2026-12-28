//! Bounded git log co-change miner, disk cache, and missing-partner checks.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use blake3::Hasher;
use globset::{Glob, GlobMatcher};
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation},
    plan::{AuditLevel, CoChangeAllowPair, CoChangeConfig, EvidenceStatus, HistoryConfig},
    private_io::{ParentDirPolicy, read_private, write_private_atomic_with_policy},
};
use serde::{Deserialize, Serialize};

use super::{CO_CHANGE_RULE_ID, SHALLOW_HISTORY_RULE_ID};
use crate::line_span;

const CACHE_SCHEMA_VERSION: u32 = 1;
const MAX_COCHANGE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SAMPLE_COMMITS: usize = 3;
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

#[derive(Debug, Serialize, Deserialize)]
struct PersistedCoChangeCache {
    schema_version: u32,
    map: CoChangeMap,
}

struct CompiledIgnorePattern {
    negated: bool,
    matcher: GlobMatcher,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepoDepth {
    Full,
    Shallow,
}

impl RepoDepth {
    const fn is_shallow(self) -> bool {
        matches!(self, Self::Shallow)
    }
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
    if let Some(cached) = load_cached_map(&cache_path, &head_sha, &config_hash, depth) {
        return (cached, CoChangeSource::CacheHit);
    }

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MineOutcome {
    Complete,
    Failed,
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
            diagnostics.push(Diagnostic {
                rule_id: SHALLOW_HISTORY_RULE_ID.to_owned(),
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
                related: Vec::new(),
            });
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

    CoChangeOutcome {
        diagnostics,
        evidence_status,
        source,
        observed_commits: map.total_commits_seen,
        is_shallow: map.is_shallow,
    }
}

/// Parses a `git log --no-merges --name-only --format=COMMIT:%H` stream into a
/// [`CoChangeMap`].
pub fn parse_git_log_stream<R: BufRead>(
    reader: R,
    config: &CoChangeConfig,
    repo_ignore_patterns: &[String],
) -> CoChangeMap {
    parse_git_log_stream_checked(reader, config, repo_ignore_patterns).unwrap_or_default()
}

fn parse_git_log_stream_checked<R: BufRead>(
    mut reader: R,
    config: &CoChangeConfig,
    repo_ignore_patterns: &[String],
) -> io::Result<CoChangeMap> {
    let repo_ignores = compile_ordered_ignores(repo_ignore_patterns);
    let extra_ignores = compile_plain_globs(&config.ignore_paths);
    let mut acc = CommitAccumulator {
        config,
        repo_ignores: &repo_ignores,
        extra_ignores: &extra_ignores,
        map: CoChangeMap::default(),
        pairs: BTreeMap::new(),
    };

    let mut current_sha: Option<String> = None;
    let mut current_files: BTreeSet<String> = BTreeSet::new();
    let mut buf = Vec::new();

    while reader.read_until(b'\n', &mut buf)? > 0 {
        let raw_line = String::from_utf8_lossy(&buf);
        let line = raw_line.trim();
        if !line.is_empty() {
            if let Some(sha) = line.strip_prefix("COMMIT:") {
                acc.flush(&mut current_sha, &mut current_files);
                current_sha = Some(sha.trim().to_owned());
            } else if current_sha.is_some() {
                current_files.insert(line.to_owned());
            }
        }
        buf.clear();
    }

    acc.flush(&mut current_sha, &mut current_files);
    Ok(acc.finish())
}

struct CommitAccumulator<'a> {
    config: &'a CoChangeConfig,
    repo_ignores: &'a [CompiledIgnorePattern],
    extra_ignores: &'a [GlobMatcher],
    map: CoChangeMap,
    pairs: BTreeMap<(String, String), PairCoChangeStat>,
}

impl CommitAccumulator<'_> {
    fn flush(&mut self, sha_opt: &mut Option<String>, raw_files: &mut BTreeSet<String>) {
        if let Some(sha) = sha_opt.take() {
            let age = self.map.total_commits_seen;
            self.map.total_commits_seen += 1;
            if raw_files.len() <= self.config.max_files_per_commit {
                let filtered: Vec<String> = raw_files
                    .iter()
                    .filter(|path| !is_path_ignored(path, self.repo_ignores, self.extra_ignores))
                    .cloned()
                    .collect();
                self.map.kept_commits += 1;
                if !filtered.is_empty() {
                    self.record_commit(&sha, age, &filtered);
                }
            }
        }
        raw_files.clear();
    }

    fn record_commit(&mut self, sha: &str, age: usize, filtered: &[String]) {
        let weight = commit_weight(age, self.config.decay_half_life_commits);
        let short_sha: String = sha.chars().take(8).collect();

        for path in filtered {
            let stat = self.map.files.entry(path.clone()).or_default();
            stat.count += 1;
            stat.weight += weight;
        }

        for i in 0..filtered.len() {
            let Some(a) = filtered.get(i) else {
                continue;
            };
            for b in filtered.get(i + 1..).unwrap_or(&[]) {
                let entry =
                    self.pairs
                        .entry((a.clone(), b.clone()))
                        .or_insert_with(|| PairCoChangeStat {
                            a: a.clone(),
                            b: b.clone(),
                            count: 0,
                            weight: 0.0,
                            sample_commits: Vec::new(),
                        });
                entry.count += 1;
                entry.weight += weight;
                if entry.sample_commits.len() < MAX_SAMPLE_COMMITS {
                    entry.sample_commits.push(short_sha.clone());
                }
            }
        }
    }

    fn finish(mut self) -> CoChangeMap {
        self.map.pairs = self.pairs.into_values().collect();
        self.map
    }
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
            diagnostics.push(Diagnostic {
                rule_id: CO_CHANGE_RULE_ID.to_owned(),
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
                }],
            });
        }
    }

    diagnostics
}

fn mine_git_history(
    repo_root: &Path,
    head_sha: &str,
    config_hash: &str,
    depth: RepoDepth,
    config: &CoChangeConfig,
    repo_ignore_patterns: &[String],
) -> (CoChangeMap, MineOutcome) {
    let window_arg = config.window_commits.to_string();
    let Ok(mut child) = Command::new("git")
        .current_dir(repo_root)
        .args([
            "-c",
            "core.quotePath=false",
            "log",
            "--no-merges",
            "--name-only",
            "--format=COMMIT:%H",
            "-n",
            &window_arg,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return (
            CoChangeMap {
                head_sha: head_sha.to_owned(),
                config_hash: config_hash.to_owned(),
                is_shallow: depth.is_shallow(),
                ..CoChangeMap::default()
            },
            MineOutcome::Failed,
        );
    };

    let parsed = child.stdout.take().map(|stdout| {
        parse_git_log_stream_checked(BufReader::new(stdout), config, repo_ignore_patterns)
    });
    let exited_ok = child.wait().is_ok_and(|status| status.success());
    let (mut map, outcome) = match parsed {
        Some(Ok(mined)) if exited_ok => (mined, MineOutcome::Complete),
        Some(Ok(mined)) => (mined, MineOutcome::Failed),
        Some(Err(_)) | None => (CoChangeMap::default(), MineOutcome::Failed),
    };
    head_sha.clone_into(&mut map.head_sha);
    config_hash.clone_into(&mut map.config_hash);
    map.is_shallow = depth.is_shallow();
    (map, outcome)
}

fn load_cached_map(
    cache_path: &Path,
    head_sha: &str,
    config_hash: &str,
    depth: RepoDepth,
) -> Option<CoChangeMap> {
    let bytes = read_private(cache_path, MAX_COCHANGE_CACHE_BYTES)?;
    let persisted: PersistedCoChangeCache = serde_json::from_slice(&bytes).ok()?;
    (persisted.schema_version == CACHE_SCHEMA_VERSION
        && persisted.map.head_sha == head_sha
        && persisted.map.config_hash == config_hash
        && persisted.map.is_shallow == depth.is_shallow())
    .then_some(persisted.map)
}

fn save_cached_map(cache_path: &Path, map: &CoChangeMap) {
    let payload = PersistedCoChangeCache {
        schema_version: CACHE_SCHEMA_VERSION,
        map: map.clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ =
            write_private_atomic_with_policy(cache_path, &bytes, ParentDirPolicy::PreserveExisting);
    }
}

fn resolve_head_sha(repo_root: &Path) -> Option<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["rev-parse", "--verify", "HEAD"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!sha.is_empty()).then_some(sha)
}

fn detect_repo_depth(repo_root: &Path) -> RepoDepth {
    let shallow = Command::new("git")
        .current_dir(repo_root)
        .args(["rev-parse", "--is-shallow-repository"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .is_some_and(|text| text.trim() == "true");
    if shallow { RepoDepth::Shallow } else { RepoDepth::Full }
}

fn commit_weight(age: usize, half_life: Option<usize>) -> f64 {
    half_life.map_or(1.0, |hl| {
        let age_f = usize_to_f64(age);
        let hl_f = usize_to_f64(hl.max(1));
        0.5_f64.powf(age_f / hl_f)
    })
}

fn compile_ordered_ignores(patterns: &[String]) -> Vec<CompiledIgnorePattern> {
    let mut out = Vec::with_capacity(patterns.len());
    for raw in patterns {
        let (negated, body) = raw
            .strip_prefix('!')
            .map_or((false, raw.as_str()), |rest| (true, rest));
        if let Ok(glob) = Glob::new(body) {
            out.push(CompiledIgnorePattern {
                negated,
                matcher: glob.compile_matcher(),
            });
        }
    }
    out
}

fn compile_plain_globs(patterns: &[String]) -> Vec<GlobMatcher> {
    patterns
        .iter()
        .filter_map(|raw| Glob::new(raw).ok().map(|g| g.compile_matcher()))
        .collect()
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

fn is_path_ignored(
    path: &str,
    repo_ignores: &[CompiledIgnorePattern],
    extra_ignores: &[GlobMatcher],
) -> bool {
    let mut ignored = false;
    for pat in repo_ignores {
        if pat.matcher.is_match(path) {
            ignored = !pat.negated;
        }
    }
    ignored || extra_ignores.iter().any(|m| m.is_match(path))
}

fn is_pair_allowed(a: &str, b: &str, allow_matchers: &[CompiledAllowPair]) -> bool {
    allow_matchers.iter().any(|pair| {
        (pair.a.is_match(a) && pair.b.is_match(b)) || (pair.a.is_match(b) && pair.b.is_match(a))
    })
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
