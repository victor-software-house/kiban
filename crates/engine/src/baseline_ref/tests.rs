mod fixture;

use std::process;

use kiban_core::{error::KibanError, plan::Plan};
use rstest::rstest;

use self::fixture::TestDir;
use super::{
    TempRefWorktree, filter_diagnostics_against_ref, read_git_blob_in_memory, sweep_stale_worktrees,
};
use crate::engine::CheckOptions;

#[rstest]
#[case::empty("")]
#[case::leading_dash("--upload-pack=evil")]
fn temp_ref_worktree_rejects_invalid_ref_names(#[case] bad_ref: &str) {
    let dir = TestDir::new();
    let err = TempRefWorktree::create(dir.path(), bad_ref).expect_err("invalid ref must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = err
    else {
        panic!("expected InvalidSetting, got {err:?}");
    };
    assert_eq!(name, "git ref", "setting name");
    assert_eq!(given, bad_ref, "given ref");
    assert_eq!(
        expected, "a non-empty ref not starting with '-'",
        "expected ref rule"
    );
}

#[test]
fn temp_ref_worktree_and_blob_reader_handle_non_git_dir_and_empty_diags() {
    let dir = TestDir::new();
    let err =
        TempRefWorktree::create(dir.path(), "HEAD").expect_err("non-git dir cannot add worktree");
    let KibanError::Subprocess { program, detail } = err else {
        panic!("expected Subprocess error, got {err:?}");
    };
    assert_eq!(program, "git worktree add HEAD", "subprocess label");
    assert!(!detail.is_empty(), "git stderr non-empty");

    assert_eq!(
        read_git_blob_in_memory(dir.path(), "HEAD", "src/lib.rs"),
        None,
        "non-git dir returns None for blob read"
    );

    let filtered = filter_diagnostics_against_ref(
        dir.path(),
        &Plan::default(),
        &CheckOptions::default(),
        "HEAD",
        Vec::new(),
    )
    .expect("empty diagnostics short-circuits");
    assert!(
        filtered.is_empty(),
        "empty diagnostics returns empty without creating worktree"
    );
}

#[test]
fn sweep_stale_worktrees_removes_dead_pid_dirs_and_keeps_live_or_unrelated() {
    let dir = TestDir::new();
    let base = dir.mkdir("worktrees");
    let unrelated = dir.mkdir("worktrees/other-dir");
    let no_hyphen = dir.mkdir("worktrees/ref-only");
    let bad_pid = dir.mkdir("worktrees/ref-notanumber-0");
    let live_pid = dir.mkdir(&format!("worktrees/ref-{}-0", process::id()));
    let dead_pid = dir.mkdir("worktrees/ref-99999999-0");

    sweep_stale_worktrees(dir.path(), &base);

    assert!(unrelated.is_dir(), "unrelated dir preserved");
    assert!(no_hyphen.is_dir(), "ref without second hyphen preserved");
    assert!(bad_pid.is_dir(), "non-numeric pid dir preserved");
    assert!(live_pid.is_dir(), "current process dir preserved");
    assert!(!dead_pid.exists(), "dead pid orphan dir swept");
}
