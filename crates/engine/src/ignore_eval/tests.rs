use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use indoc::indoc;
use kiban_core::plan::{AuditLevel, IgnoreConfig, IgnoreEntry, Severity};
use rstest::rstest;

use super::{
    INVALID_IGNORE_TAG_RULE, IgnoreAuditScope, IgnoreStack, MISSING_IGNORE_REASON_RULE,
    UNUSED_IGNORE_RULE, discover_and_filter_files, filter_ignored_paths, parse_nested_ignore_file,
};
use crate::files::FileScope;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_repo(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("kiban-ignore-eval-{name}-{}-{id}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp repo");
    dir
}

fn write_file(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, body).expect("write file");
}

fn default_keys() -> Vec<String> {
    vec![
        "reason".to_owned(),
        "task".to_owned(),
        "on-unused".to_owned(),
    ]
}

#[test]
fn ordered_negation_and_per_entry_unused_override_work() {
    let paths = vec![
        "generated/other.rs".to_owned(),
        "generated/keep.rs".to_owned(),
        "src/lib.rs".to_owned(),
    ];
    let cfg = IgnoreConfig {
        entries: vec![
            IgnoreEntry {
                paths: vec!["generated/**".to_owned(), "!generated/keep.rs".to_owned()],
                reason: Some("generated parser output".to_owned()),
                task: None,
                on_unused: None,
            },
            IgnoreEntry {
                paths: vec!["shared-template-absent/**".to_owned()],
                reason: Some("shared template glob".to_owned()),
                task: None,
                on_unused: Some(AuditLevel::Ignore),
            },
            IgnoreEntry {
                paths: vec!["dead-local/**".to_owned()],
                reason: None,
                task: None,
                on_unused: None,
            },
        ],
        on_unused_ignore: AuditLevel::Error,
        on_missing_reason: AuditLevel::Warn,
        ..IgnoreConfig::default()
    };

    let (ignored, diags) = filter_ignored_paths(&paths, &cfg).expect("filter");
    assert_eq!(
        ignored,
        vec![true, false, false],
        "negation must re-include generated/keep.rs"
    );
    let summary: Vec<(&str, Severity, &str)> = diags
        .iter()
        .map(|d| (d.rule_id.as_str(), d.severity, d.message.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                MISSING_IGNORE_REASON_RULE,
                Severity::Warn,
                r#"ignore entry ["dead-local/**"] is missing `reason`"#,
            ),
            (
                UNUSED_IGNORE_RULE,
                Severity::Error,
                r#"unused ignore entry ["dead-local/**"]"#,
            ),
        ],
        "only dead-local triggers unused + missing-reason while shared template glob stays silent"
    );
}

#[test]
fn parser_handles_contiguous_blocks_blank_line_resets_negation_and_bad_tags() {
    let text = indoc! {"
        # Note: prose comments are ignored
        # reason: generated bindings
        # task: ENG-42
        # on-unused: warn
        *.pb.rs
        !keep.pb.rs

        legacy/*.ts
        # on-unused: bogus
        # reason:
        # unknown_tag: hello
        /anchored.rs
        build/
    "};

    let parsed = parse_nested_ignore_file("pkg/.kibanignore", text, &default_keys());
    assert_eq!(parsed.rules.len(), 5, "expected 5 parsed rules");

    let first = &parsed.rules[0];
    assert_eq!(first.raw_pattern, "*.pb.rs");
    assert!(!first.negated && !first.anchored && !first.dir_only);
    assert_eq!(first.span.line, 5);
    assert_eq!(first.meta.reason.as_deref(), Some("generated bindings"));
    assert_eq!(first.meta.task.as_deref(), Some("ENG-42"));
    assert_eq!(first.meta.on_unused, Some(AuditLevel::Warn));

    let second = &parsed.rules[1];
    assert_eq!(second.raw_pattern, "!keep.pb.rs");
    assert!(second.negated && !second.anchored);
    assert_eq!(second.span.line, 6);
    assert_eq!(second.meta.reason.as_deref(), Some("generated bindings"));

    let third = &parsed.rules[2];
    assert_eq!(third.raw_pattern, "legacy/*.ts");
    assert!(third.anchored && !third.negated);
    assert_eq!(third.span.line, 8);
    assert_eq!(
        third.meta.reason, None,
        "blank line must reset pending tags"
    );
    assert_eq!(third.meta.task, None);
    assert_eq!(third.meta.on_unused, None);

    let fourth = &parsed.rules[3];
    assert_eq!(fourth.pattern, "anchored.rs");
    assert!(fourth.anchored);
    assert_eq!(fourth.span.line, 12);

    let fifth = &parsed.rules[4];
    assert_eq!(fifth.pattern, "build");
    assert!(fifth.dir_only && !fifth.anchored);
    assert_eq!(fifth.span.line, 13);

    let bad_tags: Vec<(usize, Severity, &str)> = parsed
        .diagnostics
        .iter()
        .map(|d| (d.span.line, d.severity, d.rule_id.as_str()))
        .collect();
    assert_eq!(
        bad_tags,
        vec![
            (9, Severity::Error, INVALID_IGNORE_TAG_RULE),
            (10, Severity::Error, INVALID_IGNORE_TAG_RULE),
            (11, Severity::Warn, INVALID_IGNORE_TAG_RULE),
        ],
        "bad tags report exact lines and severities"
    );
}

#[test]
fn deepest_wins_multi_level_negation_and_sibling_bounds() {
    let repo = temp_repo("deepest-wins");
    write_file(&repo, "fixtures/other.rs", "// skip\n");
    write_file(
        &repo,
        "fixtures/gold/.kibanignore",
        indoc! {"
            # reason: golden valid fixture must be checked
            !valid.rs
        "},
    );
    write_file(&repo, "fixtures/gold/valid.rs", "// check\n");
    write_file(&repo, "fixtures/gold/bad.rs", "// skip\n");
    write_file(
        &repo,
        "crates/a/.kibanignore",
        indoc! {"
            # reason: temp generated files in crate a
            *.tmp.rs
        "},
    );
    write_file(&repo, "crates/a/sample.tmp.rs", "// skip\n");
    write_file(&repo, "crates/a/keep.rs", "// check\n");
    write_file(&repo, "crates/b/sample.tmp.rs", "// check\n");

    let cfg = IgnoreConfig {
        entries: vec![IgnoreEntry {
            paths: vec!["fixtures/**".to_owned()],
            reason: Some("test fixtures".to_owned()),
            task: None,
            on_unused: None,
        }],
        on_unused_ignore: AuditLevel::Error,
        on_missing_reason: AuditLevel::Error,
        ..IgnoreConfig::default()
    };

    let (kept, diags) =
        discover_and_filter_files(&repo, &[], &cfg, &FileScope::All).expect("discover and filter");
    let _ = fs::remove_dir_all(&repo);

    let kept_paths: Vec<&str> = kept.iter().map(|f| f.display_path.as_str()).collect();
    assert_eq!(
        kept_paths,
        vec![
            "crates/a/keep.rs",
            "crates/b/sample.tmp.rs",
            "fixtures/gold/valid.rs",
        ],
        "child negation re-includes valid.rs while crates/a rule stays inside crates/a"
    );
    assert!(
        diags.is_empty(),
        "all rules matched and had reasons: {diags:?}"
    );
}

#[rstest]
#[case::unlimited(None, vec!["fixtures/gold/valid.rs"])]
#[case::depth_1(Some(1), vec![])]
#[case::depth_2(Some(2), vec!["fixtures/gold/valid.rs"])]
fn max_nested_depth_bounds_negation_lookahead(
    #[case] max_depth: Option<usize>,
    #[case] expected_kept: Vec<&str>,
) {
    let repo = temp_repo("depth-cap");
    write_file(&repo, "fixtures/other.rs", "// skip\n");
    write_file(
        &repo,
        "fixtures/gold/.kibanignore",
        indoc! {"
            # reason: check golden file
            !valid.rs
        "},
    );
    write_file(&repo, "fixtures/gold/valid.rs", "// keep when depth >= 2\n");

    let cfg = IgnoreConfig {
        entries: vec![IgnoreEntry {
            paths: vec!["fixtures/**".to_owned()],
            reason: Some("fixtures".to_owned()),
            task: None,
            on_unused: None,
        }],
        max_nested_depth: max_depth,
        ..IgnoreConfig::default()
    };

    let (kept, _diags) =
        discover_and_filter_files(&repo, &[], &cfg, &FileScope::All).expect("discover");
    let _ = fs::remove_dir_all(&repo);

    let kept_paths: Vec<&str> = kept.iter().map(|f| f.display_path.as_str()).collect();
    assert_eq!(kept_paths, expected_kept);
}

#[test]
fn audits_report_exact_file_line_severity_and_skip_out_of_scope_folders() {
    let repo = temp_repo("audits");
    write_file(
        &repo,
        "pkg/.kibanignore",
        indoc! {"
            legacy/*.ts

            # reason: unused rule with local warn override
            # on-unused: warn
            dead/*.ts
        "},
    );
    write_file(&repo, "pkg/legacy/a.ts", "export const a = 1;\n");
    write_file(&repo, "other/.kibanignore", "ghost/*.ts\n");
    write_file(&repo, "other/keep.ts", "export const b = 2;\n");

    let cfg = IgnoreConfig {
        on_unused_ignore: AuditLevel::Error,
        on_missing_reason: AuditLevel::Error,
        ..IgnoreConfig::default()
    };

    let mut stack = IgnoreStack::new(cfg, &[]).expect("stack");
    stack.discover_nested_files(&repo).expect("discover nested");
    assert!(stack.evaluate_path_loaded("pkg/legacy/a.ts"));
    assert!(!stack.evaluate_path_loaded("other/keep.ts"));

    let full_diags = stack.audit_diagnostics(IgnoreAuditScope::Full);
    let full_summary: Vec<(&str, usize, Severity, &str)> = full_diags
        .iter()
        .map(|d| (d.path.as_str(), d.span.line, d.severity, d.rule_id.as_str()))
        .collect();
    assert_eq!(
        full_summary,
        vec![
            (
                "other/.kibanignore",
                1,
                Severity::Error,
                MISSING_IGNORE_REASON_RULE
            ),
            ("other/.kibanignore", 1, Severity::Error, UNUSED_IGNORE_RULE),
            (
                "pkg/.kibanignore",
                1,
                Severity::Error,
                MISSING_IGNORE_REASON_RULE
            ),
            ("pkg/.kibanignore", 5, Severity::Warn, UNUSED_IGNORE_RULE),
        ],
        "exact file, line, severity, and local # on-unused: warn override"
    );

    // Scoped runs skip other/.kibanignore and unused-rule checks.
    let active = vec!["pkg/legacy/a.ts".to_owned()];
    let scoped_diags = stack.audit_diagnostics(IgnoreAuditScope::Scoped(&active));
    let scoped_summary: Vec<(&str, usize, Severity, &str)> = scoped_diags
        .iter()
        .map(|d| (d.path.as_str(), d.span.line, d.severity, d.rule_id.as_str()))
        .collect();
    assert_eq!(
        scoped_summary,
        vec![(
            "pkg/.kibanignore",
            1,
            Severity::Error,
            MISSING_IGNORE_REASON_RULE
        )],
        "scoped run skips out-of-scope folders and unused-rule noise"
    );

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn subtree_cache_invalidation_preserves_sibling_frames() {
    let repo = temp_repo("cache-subtree");
    write_file(
        &repo,
        "crates/a/.kibanignore",
        indoc! {"
            # reason: skip a
            *.gen.rs
        "},
    );
    write_file(
        &repo,
        "crates/b/.kibanignore",
        indoc! {"
            # reason: skip b
            *.gen.rs
        "},
    );

    let mut stack = IgnoreStack::new(IgnoreConfig::default(), &[]).expect("stack");
    assert!(
        stack
            .is_path_ignored_live(&repo, "crates/a/foo.gen.rs")
            .expect("check a")
    );
    assert!(
        stack
            .is_path_ignored_live(&repo, "crates/b/bar.gen.rs")
            .expect("check b")
    );
    let compiled_initial = stack.frames_compiled();
    assert_eq!(compiled_initial, 2, "compiled crates/a and crates/b once");

    // A repeat run with no edits hits the cache.
    assert!(
        stack
            .is_path_ignored_live(&repo, "crates/a/foo.gen.rs")
            .expect("recheck a")
    );
    assert!(
        stack
            .is_path_ignored_live(&repo, "crates/b/bar.gen.rs")
            .expect("recheck b")
    );
    assert_eq!(
        stack.frames_compiled(),
        compiled_initial,
        "repeated checks must reuse cached frames"
    );

    // Editing crates/a drops only crates/a; crates/b stays cached.
    let evicted = stack.set_live_override(
        "crates/a",
        Some(
            indoc! {"
                # reason: unignore foo
                *.gen.rs
                !foo.gen.rs
            "}
            .to_owned(),
        ),
    );
    assert_eq!(evicted, 1, "only crates/a evicted");
    assert!(
        !stack
            .is_path_ignored_live(&repo, "crates/a/foo.gen.rs")
            .expect("recheck updated a")
    );
    assert_eq!(
        stack.frames_compiled(),
        compiled_initial + 1,
        "only crates/a recompiled"
    );
    assert!(
        stack
            .is_path_ignored_live(&repo, "crates/b/bar.gen.rs")
            .expect("recheck sibling b")
    );
    assert_eq!(
        stack.frames_compiled(),
        compiled_initial + 1,
        "sibling crates/b must remain cached with zero recompiles"
    );

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn generated_globs_stay_ignored_and_pruning_preserves_unused_audits() {
    let repo = temp_repo("gen-and-prune");
    write_file(
        &repo,
        "pkg/.kibanignore",
        indoc! {"
            # reason: broad negation must not override repo.generated
            !*.rs
        "},
    );
    write_file(&repo, "pkg/auto.gen.rs", "fn gen() {}\n");
    write_file(&repo, "pkg/keep.rs", "fn keep() {}\n");

    let cfg = IgnoreConfig {
        entries: vec![IgnoreEntry {
            paths: vec!["vendor".to_owned()],
            reason: Some("bare folder name does not match files".to_owned()),
            task: None,
            on_unused: Some(AuditLevel::Error),
        }],
        on_unused_ignore: AuditLevel::Error,
        ..IgnoreConfig::default()
    };
    let mut stack = IgnoreStack::new(cfg, &["**/*.gen.rs".to_owned()]).expect("build stack");
    stack.discover_nested_files(&repo).expect("discover");

    assert!(
        stack.evaluate_path_loaded("pkg/auto.gen.rs"),
        "repo.generated stays ignored even under nested !*.rs"
    );
    assert!(
        !stack.is_dir_prunable("vendor"),
        "bare root entry vendor must not prune directory without /**"
    );
    let diags = stack.audit_diagnostics(IgnoreAuditScope::Full);
    assert!(
        diags.iter().any(|d| d.rule_id == UNUSED_IGNORE_RULE),
        "pruning check must not increment hits or silence unused-ignore"
    );

    // Cached lookup avoids disk re-reads until subtree is dropped.
    assert!(
        !stack
            .is_path_ignored_cached(&repo, "pkg/keep.rs")
            .expect("cached lookup")
    );
    write_file(
        &repo,
        "pkg/.kibanignore",
        indoc! {"
            # reason: disk change unseen until invalidated
            keep.rs
        "},
    );
    assert!(
        !stack
            .is_path_ignored_cached(&repo, "pkg/keep.rs")
            .expect("still cached")
    );
    let _ = stack.invalidate_subtree("pkg");
    assert!(
        stack
            .is_path_ignored_cached(&repo, "pkg/keep.rs")
            .expect("reloaded after drop")
    );

    let _ = fs::remove_dir_all(&repo);
}
