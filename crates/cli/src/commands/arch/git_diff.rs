//! Git diff, changed-path, and ref-graph helpers for `kiban arch` and
//! `kiban check`.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
};

use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

pub(super) fn resolve_merge_base(repo_root: &Path, git_ref: &str) -> Option<String> {
    if git_ref.starts_with('-') {
        return None;
    }
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["merge-base", "HEAD", git_ref])
        .output()
        .ok();
    match out {
        Some(o) if o.status.success() => {
            let sha = String::from_utf8(o.stdout).ok()?.trim().to_owned();
            if sha.is_empty() { Some(git_ref.to_owned()) } else { Some(sha) }
        }
        _ => Some(git_ref.to_owned()),
    }
}

pub(super) fn read_git_diff(repo_root: &Path, base_ref: &str) -> Option<String> {
    if base_ref.starts_with('-') {
        return None;
    }
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["diff", "--unified=0", base_ref, "--"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

pub(super) fn collect_changed_paths(repo_root: &Path, base_ref: &str) -> Vec<String> {
    let mut paths = BTreeSet::new();
    let diff_ok = !base_ref.starts_with('-')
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
    let Ok(output) = Command::new("git")
        .current_dir(repo_root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    for raw in output.stdout.split(|&b| b == 0) {
        if let Ok(rel) = str::from_utf8(raw)
            && !rel.is_empty()
        {
            out.insert(rel.replace('\\', "/"));
        }
    }
    true
}

pub(super) fn build_git_ref_graph(repo_root: &Path, base_ref: &str) -> Option<ModuleGraph> {
    let paths_text = (!base_ref.starts_with('-'))
        .then(|| {
            Command::new("git")
                .current_dir(repo_root)
                .args(["ls-tree", "-r", "--name-only", base_ref])
                .output()
                .ok()
        })
        .flatten()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())?;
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

    let mut child = Command::new("git")
        .current_dir(repo_root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;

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
