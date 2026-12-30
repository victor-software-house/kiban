//! Streaming git log mining and disk cache for co-change pairs.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader},
    path::Path,
};

use globset::{Glob, GlobMatcher};
use kiban_core::{
    git,
    plan::CoChangeConfig,
    private_io::{ParentDirPolicy, read_private, write_private_atomic_with_policy},
};
use serde::{Deserialize, Serialize};

use super::{CACHE_SCHEMA_VERSION, CoChangeMap, PairCoChangeStat};

const MAX_COCHANGE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SAMPLE_COMMITS: usize = 3;

#[derive(Debug, Serialize, Deserialize)]
struct PersistedCoChangeCache {
    schema_version: u32,
    map: CoChangeMap,
}

struct CompiledIgnorePattern {
    negated: bool,
    matcher: GlobMatcher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoDepth {
    Full,
    Shallow,
}

impl RepoDepth {
    pub(super) const fn is_shallow(self) -> bool {
        matches!(self, Self::Shallow)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MineOutcome {
    Complete,
    Failed,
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

pub(super) fn mine_git_history(
    repo_root: &Path,
    head_sha: &str,
    config_hash: &str,
    depth: RepoDepth,
    config: &CoChangeConfig,
    repo_ignore_patterns: &[String],
) -> (CoChangeMap, MineOutcome) {
    let window_arg = config.window_commits.to_string();
    let Ok(mut child) = git::spawn_stdout(
        repo_root,
        &[
            "-c",
            "core.quotePath=false",
            "log",
            "--no-merges",
            "--name-only",
            "--format=COMMIT:%H",
            "-n",
            &window_arg,
        ],
    ) else {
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

pub(super) fn load_cached_map(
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

pub(super) fn save_cached_map(cache_path: &Path, map: &CoChangeMap) {
    let payload = PersistedCoChangeCache {
        schema_version: CACHE_SCHEMA_VERSION,
        map: map.clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ =
            write_private_atomic_with_policy(cache_path, &bytes, ParentDirPolicy::PreserveExisting);
    }
}

pub(super) fn resolve_head_sha(repo_root: &Path) -> Option<String> {
    let sha = git::stdout(repo_root, &["rev-parse", "--verify", "HEAD"]).ok()?;
    (!sha.is_empty()).then_some(sha)
}

pub(super) fn detect_repo_depth(repo_root: &Path) -> RepoDepth {
    let shallow = git::stdout(repo_root, &["rev-parse", "--is-shallow-repository"])
        .is_ok_and(|text| text == "true");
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

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
