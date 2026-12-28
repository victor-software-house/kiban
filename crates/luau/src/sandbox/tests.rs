mod fixture;

use std::{
    env, fs,
    path::PathBuf,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use indoc::indoc;
use kiban_core::{
    pack::BuiltinPackSource,
    plan::{AuditLevel, CoChangeAllowPair, DEFAULT_NESTED_IGNORE_FILENAME, MigrationRule},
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

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_repo(name: &str, init_luau: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("kiban-luau-sandbox-{name}-{}-{id}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".kiban")).expect("create .kiban dir");
    fs::write(dir.join(".kiban/init.luau"), init_luau).expect("write init.luau");
    dir
}

#[test]
fn ignore_block_parses_all_nested_knobs_and_defaults() {
    let default_dir = temp_repo("defaults", "repo { default_branch = \"main\" }\n");
    let default_plan = evaluate_plan(&default_dir, &BuiltinPackSource).expect("default plan");
    assert!(
        default_plan.ignore.nested_enabled,
        "nested walking enabled by default"
    );
    assert_eq!(
        default_plan.ignore.nested_filename, DEFAULT_NESTED_IGNORE_FILENAME,
        "default nested filename"
    );
    assert_eq!(default_plan.ignore.max_nested_depth, None);
    assert_eq!(default_plan.ignore.nested_on_unused, None);
    assert_eq!(default_plan.ignore.nested_on_missing_reason, None);
    assert_eq!(
        default_plan.ignore.nested_metadata_keys,
        vec!["reason", "task", "on-unused"]
    );
    let _ = fs::remove_dir_all(&default_dir);

    let custom_dir = temp_repo(
        "custom",
        indoc! {r#"
            ignore {
              nested_enabled = false,
              nested_filename = ".lintignore",
              max_nested_depth = 4,
              nested_on_unused = "error",
              nested_on_missing_reason = "ignore",
              nested_metadata_keys = { "Reason", "owner", "on-unused" },
              on_unused_ignore = "warn",
              on_missing_reason = "error",
              { paths = { "dist/**" }, reason = "build output" },
            }
        "#},
    );
    let plan = evaluate_plan(&custom_dir, &BuiltinPackSource).expect("custom plan");
    assert!(!plan.ignore.nested_enabled);
    assert_eq!(plan.ignore.nested_filename, ".lintignore");
    assert_eq!(plan.ignore.max_nested_depth, Some(4));
    assert_eq!(plan.ignore.nested_on_unused, Some(AuditLevel::Error));
    assert_eq!(
        plan.ignore.nested_on_missing_reason,
        Some(AuditLevel::Ignore)
    );
    assert_eq!(
        plan.ignore.nested_metadata_keys,
        vec!["reason", "owner", "on-unused"]
    );
    assert_eq!(plan.ignore.on_unused_ignore, AuditLevel::Warn);
    assert_eq!(plan.ignore.on_missing_reason, AuditLevel::Error);
    let _ = fs::remove_dir_all(&custom_dir);
}

#[test]
fn configure_ignore_overrides_nested_knobs() {
    let dir = temp_repo(
        "configure-ignore",
        indoc! {r#"
            configure "ignore" {
              nested_filename = ".customignore",
              max_nested_depth = 2,
              nested_on_unused = "error",
              nested_on_missing_reason = "warn",
              nested_metadata_keys = { "reason", "ticket" },
            }
        "#},
    );
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("configure ignore plan");
    assert_eq!(plan.ignore.nested_filename, ".customignore");
    assert_eq!(plan.ignore.max_nested_depth, Some(2));
    assert_eq!(plan.ignore.nested_on_unused, Some(AuditLevel::Error));
    assert_eq!(plan.ignore.nested_on_missing_reason, Some(AuditLevel::Warn));
    assert_eq!(plan.ignore.nested_metadata_keys, vec!["reason", "ticket"]);
    let _ = fs::remove_dir_all(&dir);
}

#[rstest]
#[case::bad_filename_slash(r#"ignore { nested_filename = "sub/.kibanignore" }"#)]
#[case::bad_filename_empty(r#"ignore { nested_filename = "" }"#)]
#[case::negative_depth("ignore { max_nested_depth = -1 }")]
#[case::bad_nested_unused(r#"ignore { nested_on_unused = "fatal" }"#)]
#[case::empty_metadata_keys("ignore { nested_metadata_keys = {} }")]
#[case::bad_metadata_key(r#"ignore { nested_metadata_keys = { "bad:key" } }"#)]
fn ignore_block_rejects_invalid_nested_settings(#[case] luau: &str) {
    let dir = temp_repo("invalid", luau);
    let result = evaluate_plan(&dir, &BuiltinPackSource);
    let _ = fs::remove_dir_all(&dir);
    assert!(
        result.is_err(),
        "invalid nested ignore config must fail: {luau}"
    );
}
