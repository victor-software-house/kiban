mod fixture;

use std::{collections::BTreeMap, fmt::Write as _, io::Cursor};

use indoc::indoc;
use kiban_core::plan::{
    AuditLevel, CoChangeAllowPair, CoChangeConfig, EvidenceStatus, HistoryConfig,
    MigrationGuardConfig, MigrationRule, Severity,
};
use rstest::rstest;

use self::fixture::TempGitRepo;
use super::{
    CO_CHANGE_RULE_ID, CoChangeSource, MIGRATION_HEURISTIC_RULE_ID, MIGRATION_RULE_ID,
    SHALLOW_HISTORY_RULE_ID, analyze_history,
    cochange::{evaluate_cochange, parse_git_log_stream},
    migrations::{evaluate_migrations, tally_diff_replacements},
};
use crate::AuditDiffContext;

#[test]
fn parse_git_log_stream_skips_bulk_commits_applies_decay_and_ignores_paths() {
    let mut stream = String::from(indoc! {"
        COMMIT:aaaa00001111
        src/schema.rs
        docs/schema.md
        Cargo.lock
        COMMIT:bbbb00002222
    "});
    for idx in 0..45 {
        let _ = writeln!(stream, "bulk/file_{idx}.rs");
    }
    stream.push_str(indoc! {"
        COMMIT:cccc00003333
        src/schema.rs
        docs/schema.md
        COMMIT:dddd00004444
        src/schema.rs
    "});

    let cfg = CoChangeConfig {
        max_files_per_commit: 30,
        decay_half_life_commits: Some(2),
        ignore_paths: vec!["Cargo.lock".to_owned()],
        ..CoChangeConfig::default()
    };
    let map = parse_git_log_stream(Cursor::new(stream.as_bytes()), &cfg, &[]);

    assert_eq!(map.total_commits_seen, 4, "all 4 commits counted");
    assert_eq!(map.kept_commits, 3, "bulk commit skipped");
    assert!(
        !map.files.contains_key("Cargo.lock"),
        "ignored lockfile stripped"
    );
    assert!(
        !map.files.contains_key("bulk/file_0.rs"),
        "bulk files excluded"
    );

    let schema = map.files.get("src/schema.rs").expect("schema stat");
    assert_eq!(schema.count, 3, "schema touched in 3 kept commits");
    // Weight at age 0 (1.0) + age 2 (0.5) + age 3 (0.5^1.5)
    let expected_schema_w = 1.0 + 0.5 + 0.5_f64.powf(1.5);
    assert!(
        (schema.weight - expected_schema_w).abs() < 1e-9,
        "decay weight matches: got {} expected {expected_schema_w}",
        schema.weight
    );

    assert_eq!(map.pairs.len(), 1, "single non-ignored pair");
    let pair = &map.pairs[0];
    assert_eq!(pair.count, 2, "pair count");
    assert_eq!(
        pair.sample_commits,
        vec!["aaaa0000".to_owned(), "cccc0000".to_owned()],
        "sample commit SHAs recorded"
    );
}

#[test]
fn parse_git_log_stream_survives_non_utf8_paths() {
    let head = indoc! {"
        COMMIT:aaaa00001111
        src/schema.rs
        legacy/"};
    let tail = indoc! {"
        .rs
        COMMIT:bbbb00002222
        src/schema.rs
        docs/schema.md
    "};
    let mut raw = Vec::from(head.as_bytes());
    raw.push(0xff);
    raw.extend_from_slice(tail.as_bytes());

    let map = parse_git_log_stream(Cursor::new(raw), &CoChangeConfig::default(), &[]);
    assert_eq!(map.total_commits_seen, 2, "both commits observed");
    assert_eq!(map.kept_commits, 2, "both commits kept");
    assert_eq!(
        map.files.get("src/schema.rs").map(|f| f.count),
        Some(2),
        "valid UTF-8 paths before and after non-UTF-8 line remain intact"
    );
    assert!(
        map.files.contains_key("docs/schema.md"),
        "later commits still parsed after non-UTF-8 path bytes"
    );
}

#[test]
fn cochange_flags_missing_partner_caches_map_and_prunes_deleted_files() {
    let repo = TempGitRepo::init("cochange-cache");
    for idx in 0..8 {
        repo.write("src/schema.rs", &format!("pub const V: u32 = {idx};\n"));
        repo.write("docs/schema.md", &format!("# Schema v{idx}\n"));
        repo.commit_all(&format!("cochange {idx}"));
    }
    for idx in 8..10 {
        repo.write("src/schema.rs", &format!("pub const V: u32 = {idx};\n"));
        repo.commit_all(&format!("schema-only {idx}"));
    }

    let mut cfg = HistoryConfig::default();
    cfg.co_change.enabled = true;
    cfg.co_change.min_history_commits = 10;
    cfg.co_change.min_co_change_count = 5;
    cfg.co_change.min_confidence = 0.70;

    let changed = vec!["src/schema.rs".to_owned()];
    let first = evaluate_cochange(repo.path(), &cfg, &changed, &[]);
    assert_eq!(first.source, CoChangeSource::Mined, "cold run mines git");
    assert_eq!(
        first.evidence_status,
        EvidenceStatus::Complete,
        "10 commits meets min_history_commits=10"
    );
    assert_eq!(first.diagnostics.len(), 1, "flags missing partner");
    assert_eq!(first.diagnostics[0].rule_id, CO_CHANGE_RULE_ID, "rule id");
    assert_eq!(
        first.diagnostics[0].message,
        "edited `src/schema.rs` without co-change partner `docs/schema.md` (8/10 commits, 80%)",
        "expected exact partner message and 80% coupling ratio"
    );

    // Repeat run at identical HEAD and config must read from .kiban/cache/.
    let second = evaluate_cochange(repo.path(), &cfg, &changed, &[]);
    assert_eq!(
        second.source,
        CoChangeSource::CacheHit,
        "repeat run at same HEAD reuses cache without git log"
    );
    assert_eq!(second.diagnostics, first.diagnostics, "identical results");

    // Changing a mining knob invalidates the cache key.
    let mut tuned_cfg = cfg.clone();
    tuned_cfg.co_change.window_commits = 250;
    let after_config_edit = evaluate_cochange(repo.path(), &tuned_cfg, &changed, &[]);
    assert_eq!(
        after_config_edit.source,
        CoChangeSource::Mined,
        "config change invalidates cache"
    );

    // Exempting the pair suppresses the report symmetrically.
    let mut allowed_cfg = cfg.clone();
    allowed_cfg.co_change.allow_pairs = vec![CoChangeAllowPair {
        a: "docs/schema.md".to_owned(),
        b: "src/schema.rs".to_owned(),
        reason: Some("independent edits".to_owned()),
    }];
    let exempted = evaluate_cochange(repo.path(), &allowed_cfg, &changed, &[]);
    assert!(
        exempted.diagnostics.is_empty(),
        "allow_pairs suppresses report"
    );

    // Deleting the partner from the working tree prunes it from reports.
    repo.remove("docs/schema.md");
    let pruned = evaluate_cochange(repo.path(), &cfg, &changed, &[]);
    assert!(
        pruned.diagnostics.is_empty(),
        "deleted partner drops out of recommendations"
    );

    // A new commit changes HEAD and resets the cache.
    repo.write("docs/schema.md", "# Restored\n");
    repo.commit_all("restore docs");
    let after_commit = evaluate_cochange(repo.path(), &cfg, &changed, &[]);
    assert_eq!(
        after_commit.source,
        CoChangeSource::Mined,
        "new HEAD invalidates cache"
    );
}

#[rstest]
#[case::warn(AuditLevel::Warn, Some(Severity::Warn))]
#[case::error(AuditLevel::Error, Some(Severity::Error))]
#[case::ignore(AuditLevel::Ignore, None)]
fn shallow_clone_marks_degraded_history_and_honors_audit_level(
    #[case] level: AuditLevel,
    #[case] expected_severity: Option<Severity>,
) {
    let origin = TempGitRepo::init("shallow-origin");
    for idx in 0..5 {
        origin.write("src/lib.rs", &format!("pub const N: u32 = {idx};\n"));
        origin.commit_all(&format!("commit {idx}"));
    }
    let shallow = TempGitRepo::shallow_clone_of(&origin, "shallow-clone");

    let mut cfg = HistoryConfig::default();
    cfg.co_change.enabled = true;
    cfg.co_change.min_history_commits = 20;
    cfg.on_shallow_history = level;

    let outcome = evaluate_cochange(shallow.path(), &cfg, &["src/lib.rs".to_owned()], &[]);
    assert!(outcome.is_shallow, "shallow clone detected");
    assert_eq!(
        outcome.evidence_status,
        EvidenceStatus::DegradedHistory,
        "shallow clone marks DegradedHistory"
    );

    match expected_severity {
        Some(sev) => {
            assert_eq!(outcome.diagnostics.len(), 1, "one shallow diagnostic");
            assert_eq!(
                outcome.diagnostics[0].rule_id, SHALLOW_HISTORY_RULE_ID,
                "shallow rule id"
            );
            assert_eq!(outcome.diagnostics[0].severity, sev, "shallow severity");
        }
        None => assert!(
            outcome.diagnostics.is_empty(),
            "ignore suppresses shallow diagnostic while preserving DegradedHistory"
        ),
    }
}

#[test]
fn declarative_migration_guard_lists_remaining_sites_and_honors_scope_and_cap() {
    let repo = TempGitRepo::init("migrations-declarative");
    repo.write(
        "src/legacy.rs",
        indoc! {"
            pub fn legacy_parse(_s: &str) -> u32 { 0 }
            pub fn parse_v2(_s: &str) -> u32 { 1 }
        "},
    );
    repo.write(
        "src/a.rs",
        indoc! {r#"
            pub fn run_a() -> u32 {
                legacy_parse("a")
            }
        "#},
    );
    repo.write(
        "src/b.rs",
        indoc! {r#"
            pub fn run_b() -> u32 {
                legacy_parse("b")
            }
        "#},
    );
    repo.write(
        "other/ignored.rs",
        indoc! {r#"
            pub fn run_other() -> u32 {
                legacy_parse("c")
            }
        "#},
    );

    let entries =
        repo.index_rust_files(&["src/legacy.rs", "src/a.rs", "src/b.rs", "other/ignored.rs"]);
    let cfg = MigrationGuardConfig {
        enabled: true,
        severity: AuditLevel::Warn,
        rules: vec![MigrationRule {
            from: "legacy_parse".to_owned(),
            to: "parse_v2".to_owned(),
            allow_remaining: 0,
            scope: "src/**/*.rs".to_owned(),
            reason: Some("finish parser v2".to_owned()),
        }],
        ..MigrationGuardConfig::default()
    };

    let diags = evaluate_migrations(repo.path(), &entries, &cfg, None, None);
    let paths: Vec<&str> = diags.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["src/a.rs", "src/b.rs"],
        "excludes fn definition and out-of-scope file"
    );
    assert!(
        diags
            .iter()
            .all(|d| d.rule_id == MIGRATION_RULE_ID && d.message.contains("parse_v2")),
        "diagnostics name parse_v2: {diags:?}"
    );

    let capped_cfg = MigrationGuardConfig {
        max_remaining_report: 1,
        ..cfg.clone()
    };
    let capped = evaluate_migrations(repo.path(), &entries, &capped_cfg, None, None);
    assert_eq!(capped.len(), 1, "capped at max_remaining_report");

    let allowed_cfg = MigrationGuardConfig {
        rules: vec![MigrationRule {
            allow_remaining: 2,
            ..cfg.rules[0].clone()
        }],
        ..cfg
    };
    let allowed = evaluate_migrations(repo.path(), &entries, &allowed_cfg, None, None);
    assert!(
        allowed.is_empty(),
        "allow_remaining=2 permits 2 remaining sites"
    );
}

#[test]
fn heuristic_migration_guard_flags_remaining_straggler_after_diff_replacements() {
    let diff = indoc! {"
        diff --git a/src/callers.rs b/src/callers.rs
        --- a/src/callers.rs
        +++ b/src/callers.rs
        @@ -2,3 +2,3 @@
        -pub fn c1() { old_helper(1); }
        -pub fn c2() { old_helper(2); }
        -pub fn c3() { old_helper(3); }
        +pub fn c1() { new_helper(1); }
        +pub fn c2() { new_helper(2); }
        +pub fn c3() { new_helper(3); }
    "};
    let mut counts = BTreeMap::new();
    tally_diff_replacements(diff, &mut counts);
    assert_eq!(
        counts.get(&("old_helper".to_owned(), "new_helper".to_owned())),
        Some(&3),
        "3 replacements tallied"
    );

    let repo = TempGitRepo::init("migrations-heuristic");
    repo.write(
        "src/callers.rs",
        indoc! {"
            pub fn old_helper(_x: u32) {}
            pub fn new_helper(_x: u32) {}
            pub fn c1() { new_helper(1); }
            pub fn c2() { new_helper(2); }
            pub fn c3() { new_helper(3); }
            pub fn straggler() { old_helper(4); }
        "},
    );
    repo.commit_all("base");
    let entries = repo.index_rust_files(&["src/callers.rs"]);

    let mut cfg = HistoryConfig::default();
    cfg.migrations.enabled = true;
    cfg.migrations.heuristic_enabled = true;
    cfg.migrations.min_migrated_sites = 3;

    let report = analyze_history(
        repo.path(),
        &entries,
        &cfg,
        &AuditDiffContext {
            baseline_graph: None,
            unified_diff: Some(diff),
            changed_paths: None,
            base_ref: Some("HEAD"),
        },
        &[],
    );
    assert_eq!(report.diagnostics.len(), 1, "one remaining straggler");
    assert_eq!(
        report.diagnostics[0].rule_id, MIGRATION_HEURISTIC_RULE_ID,
        "heuristic rule id"
    );
    assert_eq!(report.diagnostics[0].span.line, 6, "straggler on line 6");
    assert_eq!(
        report.diagnostics[0].message,
        "possible unfinished migration: `old_helper` replaced by `new_helper` at 3 site(s), but `old_helper` is still called here (1 remaining)",
        "heuristic message names both old_helper and new_helper"
    );
}
