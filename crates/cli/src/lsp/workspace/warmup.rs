//! Background warmup scanner building [`WarmupSnapshot`] off the LSP thread.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, sync_channel},
    thread::Builder,
};

use kiban_core::{cache::DuplicateFragment, plan::Plan};
use kiban_engine::{
    duplicates::DuplicateRunner, files::FileScope, ignore_eval::discover_and_filter_files,
};
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{
    Parser,
    dynamic::DynamicGrammarRegistry,
    generated::{GeneratedFilterConfig, classify_generated},
};

use super::{DiskStamp, extract_duplicate_fragments, parse_source, read_disk_stamp};

/// Completed background warmup snapshot of workspace index and clone fragments.
pub(in crate::lsp) struct WarmupSnapshot {
    pub(super) index: WorkspaceIndex,
    pub(super) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
    pub(super) markdown_paths: Vec<String>,
    pub(super) disk_stamps: BTreeMap<String, DiskStamp>,
    pub(super) skipped_paths: Vec<String>,
}

/// Spawns a background warmup thread that scans the workspace into a
/// [`WarmupSnapshot`] without blocking LSP `initialize`.
pub(in crate::lsp) fn spawn_warmup(
    repo_root: PathBuf,
    plan: Plan,
    dynamic_grammars: DynamicGrammarRegistry,
) -> Receiver<WarmupSnapshot> {
    let (tx, rx) = sync_channel(1);
    let _ = Builder::new()
        .name("kiban-lsp-warmup".to_owned())
        .spawn(move || {
            let snapshot = build_warmup_snapshot(&repo_root, &plan, &dynamic_grammars);
            let _ = tx.send(snapshot);
        });
    rx
}

pub(super) fn build_warmup_snapshot(
    repo_root: &Path,
    plan: &Plan,
    dynamic_grammars: &DynamicGrammarRegistry,
) -> WarmupSnapshot {
    let mut index = WorkspaceIndex::new();
    let mut fragments = BTreeMap::new();
    let mut markdown_paths = Vec::new();
    let mut disk_stamps = BTreeMap::new();
    let mut skipped_paths = Vec::new();
    let runner = DuplicateRunner::from_plan(plan, &[]).ok().flatten();
    let Ok((discovered, _audit)) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        &FileScope::All,
    ) else {
        return WarmupSnapshot {
            index,
            fragments,
            markdown_paths,
            disk_stamps,
            skipped_paths,
        };
    };
    let generated_cfg = GeneratedFilterConfig::default();
    let index_cfg = IndexConfig::from_dynamic_registry(dynamic_grammars);
    let mut parser = Parser::new();

    for file in discovered {
        if Path::new(&file.display_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            markdown_paths.push(file.display_path.clone());
        }
        let stamp = read_disk_stamp(&file.path);
        let Ok(bytes) = fs::read(&file.path) else {
            skipped_paths.push(file.display_path);
            continue;
        };
        if let Some(meta) = stamp {
            disk_stamps.insert(file.display_path.clone(), meta);
        }
        let parsed = (classify_generated(&file.display_path, &bytes, &generated_cfg).is_none())
            .then(|| parse_source(&file.display_path, &bytes, dynamic_grammars, &mut parser))
            .flatten();
        let Some((lang, tree)) = parsed else {
            skipped_paths.push(file.display_path);
            continue;
        };
        let entry = extract_file_entry(&file.display_path, lang.clone(), &tree, &bytes, &index_cfg);
        index.upsert_entry(entry);
        if let Some(dup_runner) = runner.as_ref() {
            let frags = extract_duplicate_fragments(
                &file.display_path,
                &lang,
                &tree,
                &bytes,
                plan,
                dup_runner,
                dynamic_grammars,
            );
            if !frags.is_empty() {
                fragments.insert(file.display_path, frags);
            }
        }
    }

    WarmupSnapshot {
        index,
        fragments,
        markdown_paths,
        disk_stamps,
        skipped_paths,
    }
}
