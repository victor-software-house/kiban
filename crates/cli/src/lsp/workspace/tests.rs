use std::path::Path;

use kiban_core::plan::Plan;
use kiban_syntax::{
    dynamic::DynamicGrammarRegistry,
    lang::{Language, LanguageId},
};

use super::{MarkdownVisibility, SyntaxErrorPolicy, WorkspacePool, detect_language};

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
