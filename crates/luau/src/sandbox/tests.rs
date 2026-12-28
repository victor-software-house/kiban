mod fixture;

use kiban_core::{
    pack::BuiltinPackSource,
    plan::{AuditLevel, CoChangeAllowPair, MigrationRule},
};
use rstest::rstest;

use self::fixture::SandboxDir;
use super::evaluate_plan;

#[test]
fn luau_configure_history_populates_all_knobs_and_empty_tables() {
    let dir = SandboxDir::new("history-ok");
    let _ = dir.stage_fixture("history_init.luau", ".kiban/init.luau");

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource).expect("evaluate Luau plan");
    let cfg = plan
        .resolve_history_config()
        .expect("resolve HistoryConfig from Luau plan");

    assert_eq!(cfg.on_shallow_history, AuditLevel::Error, "shallow level");
    assert!(cfg.co_change.enabled, "co_change enabled");
    assert_eq!(cfg.co_change.severity, AuditLevel::Error, "co_change sev");
    assert_eq!(cfg.co_change.window_commits, 300, "window");
    assert_eq!(cfg.co_change.min_history_commits, 15, "min_history");
    assert_eq!(cfg.co_change.max_files_per_commit, 20, "max_files");
    assert_eq!(cfg.co_change.min_co_change_count, 4, "min_count");
    assert_eq!(
        cfg.co_change.min_confidence.to_bits(),
        0.75_f64.to_bits(),
        "min_confidence"
    );
    assert_eq!(
        cfg.co_change.decay_half_life_commits,
        Some(40),
        "decay half-life"
    );
    assert!(
        cfg.co_change.ignore_paths.is_empty(),
        "empty Luau table decodes to empty Vec"
    );
    assert_eq!(
        cfg.co_change.allow_pairs,
        vec![CoChangeAllowPair {
            a: "Cargo.toml".to_owned(),
            b: "README.md".to_owned(),
            reason: Some("independent edits".to_owned()),
        }],
        "allow_pairs decoded"
    );
    assert!(cfg.migrations.enabled, "migrations enabled");
    assert_eq!(cfg.migrations.severity, AuditLevel::Warn, "migrations sev");
    assert!(cfg.migrations.heuristic_enabled, "heuristic enabled");
    assert_eq!(cfg.migrations.heuristic_window_commits, 25, "heur window");
    assert_eq!(cfg.migrations.min_migrated_sites, 4, "min_migrated");
    assert_eq!(cfg.migrations.max_remaining_report, 12, "max_remaining");
    assert_eq!(
        cfg.migrations.rules,
        vec![MigrationRule {
            from: "legacy_parse".to_owned(),
            to: "parse_v2".to_owned(),
            allow_remaining: 1,
            scope: "src/**/*.rs".to_owned(),
            reason: Some("finish parser rollout".to_owned()),
        }],
        "migration rules decoded"
    );
}

#[rstest]
#[case::bad_confidence(r#"configure "history" { co_change = { min_confidence = 1.5 } }"#)]
#[case::bad_window(r#"configure "history" { co_change = { window_commits = 0 } }"#)]
#[case::unknown_field(r#"configure "history" { bogus = true }"#)]
fn luau_configure_history_rejects_out_of_range_settings(#[case] luau: &str) {
    let dir = SandboxDir::new("history-bad");
    let _ = dir.write(".kiban/init.luau", luau);

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource).expect("Luau syntax valid");
    assert!(
        plan.resolve_history_config().is_err(),
        "invalid history config must fail validation"
    );
}
