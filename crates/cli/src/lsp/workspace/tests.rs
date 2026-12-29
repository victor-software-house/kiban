use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use ctl_core::fixture::Suite;
use kiban_core::plan::Plan;
use kiban_index::WorkspaceIndex;
use kiban_syntax::{
    dynamic::DynamicGrammarRegistry,
    lang::{Language, LanguageId},
};

use super::{
    DiskStamp, MarkdownVisibility, SyntaxErrorPolicy, WarmupSnapshot, WorkspacePool,
    detect_language, read_disk_stamp, warmup::build_warmup_snapshot,
};

#[test]
fn workspace_pool_handles_syntax_errors_shebangs_and_missing_disk_files() {
    let mut pool = WorkspacePool::new();
    let plan = Plan::default();
    let empty_registry = DynamicGrammarRegistry::empty();
    let broken = pool
        .update_buffer(
            &plan,
            None,
            &empty_registry,
            "src/bad.rs",
            "pub fn broken( {",
            SyntaxErrorPolicy::SkipPeers,
        )
        .expect("broken outcome");
    assert!(
        broken.has_syntax_error && !broken.delta.dup_changed,
        "SkipPeers guards syntax errors"
    );
    let ok = pool
        .update_buffer(
            &plan,
            None,
            &empty_registry,
            "src/ok.rs",
            "pub fn ok() -> i32 { 1 }",
            SyntaxErrorPolicy::IncludePeers,
        )
        .expect("valid outcome");
    assert!(!ok.has_syntax_error, "valid code parses cleanly");
    pool.sync_markdown_path(
        Path::new("/nonexistent-kiban-dir"),
        "README.md",
        MarkdownVisibility::Ignored,
    );
    assert_eq!(pool.markdown_paths(), Vec::<String>::new());
    pool.reload_from_disk(
        Path::new("/nonexistent-kiban-dir"),
        &plan,
        None,
        &empty_registry,
        "src/ok.rs",
    );
    assert_eq!(
        detect_language("bin/tool", b"#!/usr/bin/env bash\n", &empty_registry),
        Some(LanguageId::Builtin(Language::Bash)),
        "shebang detects bash"
    );
}

#[test]
fn workspace_pool_closed_file_refresh_covers_same_hash_invalid_utf8_and_retry_stamps() {
    let suite = Suite::new("lsp-pool-refresh");
    let repo = suite.scenario("repo");
    let rel = "src/lib.rs";
    let abs = repo.file(rel, "pub fn answer() -> i32 { 42 }\n");

    let mut pool = WorkspacePool::new();
    let plan = Plan::default();
    let empty_registry = DynamicGrammarRegistry::empty();
    let open = BTreeSet::new();

    pool.reload_from_disk(repo.path(), &plan, None, &empty_registry, rel);
    assert!(pool.index().get_by_path(rel).is_some());

    let stale_stamp = DiskStamp {
        modified: None,
        len: 0,
    };
    pool.disk_stamps.insert(rel.to_owned(), stale_stamp);
    pool.refresh_closed_files_from_disk(repo.path(), &plan, None, &empty_registry, &open);
    assert_eq!(pool.disk_stamps.get(rel), read_disk_stamp(&abs).as_ref());
    assert!(pool.index().get_by_path(rel).is_some());

    let _ = repo.file(rel, [0xff_u8, 0xfe, 0xfd]);
    pool.refresh_closed_files_from_disk(repo.path(), &plan, None, &empty_registry, &open);
    assert!(pool.index().get_by_path(rel).is_none());
    assert_eq!(pool.missing_paths, BTreeSet::from([rel.to_owned()]));
    assert!(pool.disk_stamps.contains_key(rel));

    pool.retry_skipped_files();
    assert!(!pool.disk_stamps.contains_key(rel));

    let _ = repo.file(rel, "pub fn recovered() -> i32 { 7 }\n");
    pool.refresh_closed_files_from_disk(repo.path(), &plan, None, &empty_registry, &open);
    assert!(pool.index().get_by_path(rel).is_some());
    assert!(pool.missing_paths.is_empty());

    let snapshot = build_warmup_snapshot(repo.path(), &plan, &empty_registry);
    let _ = repo.file("notes.txt", "plain text\n");
    let skipped_snap = build_warmup_snapshot(repo.path(), &plan, &empty_registry);
    assert_eq!(skipped_snap.skipped_paths, vec!["notes.txt".to_owned()]);
    assert!(skipped_snap.disk_stamps.contains_key("notes.txt"));

    pool.apply_warmup(snapshot, &open);
    let revoke_snap = WarmupSnapshot {
        index: WorkspaceIndex::new(),
        fragments: BTreeMap::new(),
        markdown_paths: Vec::new(),
        disk_stamps: skipped_snap.disk_stamps,
        skipped_paths: vec![rel.to_owned(), "notes.txt".to_owned()],
    };
    pool.apply_warmup(revoke_snap, &open);
    assert!(pool.index().get_by_path(rel).is_none());
    assert!(pool.disk_stamps.contains_key("notes.txt"));
    assert_eq!(
        pool.missing_paths,
        BTreeSet::from([rel.to_owned(), "notes.txt".to_owned()])
    );
}
