//! Git diff, changed-path, and ref-graph helpers for `kiban arch` and
//! `kiban check`.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    thread,
};

use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_core::git;
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

pub(super) fn resolve_merge_base(repo_root: &Path, git_ref: &str) -> Option<String> {
    let valid_ref = git::validate_ref_arg(git_ref).ok()?;
    match git::stdout(repo_root, &["merge-base", "HEAD", valid_ref]) {
        Ok(sha) if !sha.is_empty() => Some(sha),
        _ => Some(valid_ref.to_owned()),
    }
}

pub(super) fn read_git_diff(repo_root: &Path, base_ref: &str) -> Option<String> {
    let valid_ref = git::validate_ref_arg(base_ref).ok()?;
    git::raw_stdout(repo_root, &["diff", "--unified=0", valid_ref, "--"]).ok()
}

pub(super) fn collect_changed_paths(repo_root: &Path, base_ref: &str) -> Vec<String> {
    let mut paths = BTreeSet::new();
    let diff_ok = git::validate_ref_arg(base_ref).is_ok()
        && collect_git_z_paths(
            repo_root,
            &["diff", "--name-only", "-z", base_ref, "--"],
            &mut paths,
        );
    if !diff_ok {
        let _ = collect_git_z_paths(
            repo_root,
            &["diff", "--name-only", "-z", "HEAD", "--"],
            &mut paths,
        );
        let _ = collect_git_z_paths(
            repo_root,
            &["diff", "--name-only", "-z", "--cached"],
            &mut paths,
        );
    }
    let _ = collect_git_z_paths(
        repo_root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        &mut paths,
    );
    paths.into_iter().collect()
}

fn collect_git_z_paths(repo_root: &Path, args: &[&str], out: &mut BTreeSet<String>) -> bool {
    let Ok(found) = git::nul_paths(repo_root, args) else {
        return false;
    };
    out.extend(found);
    true
}

pub(super) fn build_git_ref_graph(repo_root: &Path, base_ref: &str) -> Option<ModuleGraph> {
    let valid_ref = git::validate_ref_arg(base_ref).ok()?;
    let paths_text =
        git::raw_stdout(repo_root, &["ls-tree", "-r", "--name-only", valid_ref]).ok()?;
    let selected: Vec<(String, Option<Language>)> = paths_text
        .lines()
        .filter_map(|rel| {
            let lang = Language::from_path(Path::new(rel));
            let is_manifest =
                rel == "Cargo.toml" || rel.ends_with("/Cargo.toml") || rel == "go.mod";
            (lang.is_some() || is_manifest).then(|| (rel.to_owned(), lang))
        })
        .collect();
    if selected.is_empty() {
        return Some(ModuleGraph::default());
    }

    let mut child = git::spawn_piped(repo_root, &["cat-file", "--batch"]).ok()?;

    let mut stdin = child.stdin.take()?;
    let specs: Vec<String> = selected
        .iter()
        .map(|(rel, _)| format!("{base_ref}:{rel}\n"))
        .collect();
    let writer = thread::spawn(move || {
        for spec in specs {
            if stdin.write_all(spec.as_bytes()).is_err() {
                break;
            }
        }
    });

    let stdout = child.stdout.take()?;
    let mut reader = BufReader::new(stdout);
    let idx_cfg = IndexConfig::default();
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let mut header = String::new();

    for (rel, lang_opt) in &selected {
        header.clear();
        if reader.read_line(&mut header).ok()? == 0 {
            break;
        }
        let parts: Vec<&str> = header.split_whitespace().collect();
        let Some(size) = parts.get(2).and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        let mut blob = vec![0u8; size];
        if reader.read_exact(&mut blob).is_err() {
            break;
        }
        let mut nl = [0u8; 1];
        let _ = reader.read_exact(&mut nl);

        if let Ok(text) = String::from_utf8(blob.clone()) {
            sources.insert(rel.clone(), text);
        }
        if let Some(lang) = *lang_opt {
            let mut parser = Parser::new();
            if parser.set_language(&lang.grammar()).is_err() {
                continue;
            }
            if let Some(tree) = parser.parse(&blob, None) {
                entries.push(extract_file_entry(rel, lang, &tree, &blob, &idx_cfg));
            }
        }
    }

    let _ = writer.join();
    let _ = child.wait();

    let mut cache = StubEdgeCache::default();
    Some(ModuleGraph::build_from_sources(
        &sources, &entries, &mut cache,
    ))
}
