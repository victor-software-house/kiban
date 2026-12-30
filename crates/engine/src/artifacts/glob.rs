//! Path and glob lookup helpers for offline artifact files.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::error::KibanError;

const DEFAULT_SKIPPED_WALK_DIRS: &[&str] = &[".git", "target", "node_modules", ".pm"];

/// Matched files and unmatched globs from disk lookup.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExpandedArtifacts {
    /// Unique `(abs_path, display_path)` pairs found on disk.
    pub matched: Vec<(PathBuf, String)>,
    /// Paths or globs that matched no file.
    pub missing: Vec<String>,
}

/// Expands paths and globs under `repo_root`.
///
/// Each glob starts at its fixed dir prefix so `target/scip/*.scip` scans only
/// `target/scip`. Repo-wide globs skip `.git`, `target`, `node_modules`, and
/// `.pm` unless a pattern in that walk group names that dir. Globs that share
/// a root run in one `GlobSet` walk.
///
/// # Errors
///
/// Returns [`KibanError::InvalidPattern`] when a glob fails to compile.
pub fn expand_artifact_patterns(
    repo_root: &Path,
    patterns: &[String],
) -> Result<ExpandedArtifacts, KibanError> {
    let mut per_pattern_hits: Vec<Vec<(PathBuf, String)>> = vec![Vec::new(); patterns.len()];
    let mut glob_groups: BTreeMap<PathBuf, Vec<(usize, Glob)>> = BTreeMap::new();

    for (idx, raw) in patterns.iter().enumerate() {
        if has_glob_meta(raw) {
            let glob = Glob::new(raw)
                .map_err(|err| KibanError::invalid_pattern("artifact glob", raw, err))?;
            let prefix = literal_glob_prefix(raw);
            let walk_root = if prefix.as_os_str().is_empty() {
                repo_root.to_path_buf()
            } else {
                repo_root.join(prefix)
            };
            glob_groups.entry(walk_root).or_default().push((idx, glob));
        } else {
            let candidate = Path::new(raw);
            let abs = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                repo_root.join(candidate)
            };
            if abs.is_file()
                && let Some(slot) = per_pattern_hits.get_mut(idx)
            {
                slot.push((abs, raw.replace('\\', "/")));
            }
        }
    }

    for (walk_root, group) in glob_groups {
        if !walk_root.is_dir() {
            continue;
        }
        let mut builder = GlobSetBuilder::new();
        for (_, glob) in &group {
            builder.add(glob.clone());
        }
        let glob_set = builder
            .build()
            .map_err(|err| KibanError::invalid_pattern("artifact glob set", "*", err))?;
        let skipped_dirs: Vec<&str> = DEFAULT_SKIPPED_WALK_DIRS
            .iter()
            .copied()
            .filter(|dir_name| {
                !group.iter().any(|(pat_idx, _)| {
                    patterns
                        .get(*pat_idx)
                        .is_some_and(|raw| raw.contains(dir_name))
                })
            })
            .collect();
        let mut group_hits: Vec<BTreeMap<String, PathBuf>> = vec![BTreeMap::new(); group.len()];
        walk_matching_globset(
            repo_root,
            &walk_root,
            &glob_set,
            &skipped_dirs,
            &mut group_hits,
        );
        for ((pat_idx, _), hits) in group.into_iter().zip(group_hits) {
            if let Some(slot) = per_pattern_hits.get_mut(pat_idx) {
                for (rel, abs) in hits {
                    slot.push((abs, rel));
                }
            }
        }
    }

    let mut matched = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut missing = Vec::new();
    for (raw, hits) in patterns.iter().zip(per_pattern_hits) {
        if hits.is_empty() {
            missing.push(raw.clone());
        } else {
            for (abs, rel) in hits {
                if seen.insert(abs.to_string_lossy().into_owned()) {
                    matched.push((abs, rel));
                }
            }
        }
    }

    Ok(ExpandedArtifacts { matched, missing })
}

fn literal_glob_prefix(raw: &str) -> PathBuf {
    let mut prefix = PathBuf::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if has_glob_meta(segment) {
            break;
        }
        prefix.push(segment);
    }
    prefix
}

fn walk_matching_globset(
    repo_root: &Path,
    dir: &Path,
    glob_set: &GlobSet,
    skipped_dirs: &[&str],
    group_hits: &mut [BTreeMap<String, PathBuf>],
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let is_skipped = entry
                .file_name()
                .to_str()
                .is_some_and(|name| skipped_dirs.contains(&name));
            if !is_skipped {
                walk_matching_globset(repo_root, &path, glob_set, skipped_dirs, group_hits);
            }
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(repo_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            for matched_idx in glob_set.matches(&rel) {
                if let Some(slot) = group_hits.get_mut(matched_idx) {
                    slot.insert(rel.clone(), path.clone());
                }
            }
        }
    }
}

fn has_glob_meta(raw: &str) -> bool {
    raw.contains('*') || raw.contains('?') || raw.contains('[') || raw.contains('{')
}
