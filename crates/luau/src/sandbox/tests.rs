mod examples;
mod fixture;

use std::{
    env, fs, iter,
    path::PathBuf,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use indoc::indoc;
use insta::{Settings, assert_snapshot};
use kiban_core::{
    pack::BuiltinPackSource,
    plan::{
        AuditLevel, BoundaryEnforcement, CoChangeAllowPair, DEFAULT_NESTED_IGNORE_FILENAME,
        GrammarLibrarySpec, GrammarsCliOverrides, ImportComparator, ImportGroupStrategy,
        ImportSortMode, MigrationRule, ReexportPolicy, VisibilityPromotion,
    },
};
use rstest::rstest;

use self::fixture::SandboxDir;
use super::evaluate_plan;
use crate::luaurc::tests::fixture::TestDir;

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

#[test]
fn evaluate_plan_loads_refactor_extract_to_file_overrides() {
    let dir = temp_repo(
        "extract-file-cfg",
        r#"configure "refactor" { roi_multiplier = 1.5, extract_to_file = { preserve_headers = false, header_patterns = { go = { "^//go:build\\b", "^// Copyright" } }, reexport_at_origin = "public_only", visibility_promotion = "none", update_callers = false, enforce_boundaries = "warn", allow_existing_target = false } }"#,
    );

    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("evaluate plan");
    let _ = fs::remove_dir_all(&dir);
    let cfg = plan
        .resolve_extract_to_file_config()
        .expect("resolve extract_to_file config");
    assert!(!cfg.preserve_headers, "preserve_headers override");
    assert_eq!(cfg.reexport_at_origin, ReexportPolicy::PublicOnly);
    assert_eq!(cfg.visibility_promotion, VisibilityPromotion::None);
    assert!(!cfg.update_callers, "update_callers override");
    assert_eq!(cfg.enforce_boundaries, BoundaryEnforcement::Warn);
    assert!(!cfg.allow_existing_target, "allow_existing_target override");
    assert!(
        cfg.patterns_for_language("go").contains(&"^// Copyright"),
        "custom go header pattern preserved"
    );
}

#[test]
fn evaluate_plan_layers_dotted_extract_to_file_override() {
    let dir = temp_repo(
        "extract-file-dotted",
        r#"configure "refactor.extract_to_file" { reexport_at_origin = "always", enforce_boundaries = "ignore", header_patterns = { "^// SPDX-License-Identifier:" } }"#,
    );

    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("evaluate plan");
    let _ = fs::remove_dir_all(&dir);
    let cfg = plan
        .resolve_extract_to_file_config()
        .expect("resolve dotted config");
    assert!(cfg.preserve_headers, "default preserve_headers");
    assert_eq!(cfg.reexport_at_origin, ReexportPolicy::Always);
    assert_eq!(cfg.enforce_boundaries, BoundaryEnforcement::Ignore);
    assert_eq!(
        cfg.header_patterns.get("*").map(Vec::as_slice),
        Some(&["^// SPDX-License-Identifier:".to_owned()][..])
    );
}

#[test]
fn luau_organize_imports_and_configure_imports_resolve_overrides() {
    let dir = TestDir::new("imports-override");
    let _ = dir.write(
        "kiban.luau",
        r#"configure "imports" { organize = { enabled = true, group_strategy = "rules", default_sort_mode = "natural", min_sort_confidence = 0.80 }, auto_import = { rank_weights = { direct_over_barrel = 150.0 }, preferred_paths = { "src/core/**" } } }; organize_imports { sort_mode = "lex_sensitive", remove_unused = true }"#,
    );

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource).expect("evaluate plan");
    let cfg = plan.resolve_imports_config().expect("resolve imports");
    assert!(cfg.organize.enabled);
    assert_eq!(cfg.organize.group_strategy, ImportGroupStrategy::Rules);
    assert_eq!(cfg.organize.sort_mode, ImportSortMode::LexSensitive);
    assert_eq!(cfg.organize.default_sort_mode, ImportComparator::Natural);
    assert_eq!(
        cfg.organize.min_sort_confidence.to_bits(),
        0.80_f64.to_bits()
    );
    assert!(cfg.organize.remove_unused);
    assert_eq!(
        cfg.auto_import.rank_weights.direct_over_barrel.to_bits(),
        150.0_f64.to_bits()
    );
    assert_eq!(cfg.auto_import.preferred_paths, vec!["src/core/**"]);
}

#[test]
fn luau_organize_imports_rejects_invalid_confidence_in_phase1() {
    let dir = TestDir::new("imports-bad-conf");
    let _ = dir.write(
        "kiban.luau",
        "organize_imports { min_sort_confidence = 0.25 }\n",
    );

    let err = evaluate_plan(dir.path(), &BuiltinPackSource)
        .expect_err("out-of-range min_sort_confidence must fail in Phase 1");
    let mut settings = Settings::clone_current();
    let escaped: String = dir
        .path()
        .display()
        .to_string()
        .chars()
        .flat_map(|ch| {
            let meta = matches!(
                ch,
                '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
            );
            meta.then_some('\\').into_iter().chain(iter::once(ch))
        })
        .collect();
    settings.add_filter(&escaped, "<REPO>");
    settings.set_omit_expression(true);
    settings.bind(|| assert_snapshot!("invalid_min_sort_confidence", err.to_string()));
}

#[test]
fn task_queue_block_and_phase2_resolver_parse_and_execute() {
    use crate::worker::{Phase2Budget, TaskResolverRequest, run_task_queue_resolvers};

    let dir = SandboxDir::new("task-queue");
    dir.stage_fixture("task_queue_init.luau", ".kiban/init.luau");
    dir.write(
        "snapshot.json",
        r#"{"rows":[{"id":"T-7","status":"active","criteria":["remove skip for arch/layers"]}]}"#,
    );

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource).expect("task_queue plan");
    assert!(plan.task_queue.is_enabled());
    assert!(plan.task_queue.has_resolver);
    assert_eq!(plan.task_queue.effective_sources(), vec!["queue.json"]);
    assert_eq!(
        plan.task_queue.schema.items_path.as_deref(),
        Some("data.items")
    );
    assert_eq!(plan.task_queue.schema.id_field, "key");
    assert_eq!(plan.task_queue.schema.status_field, "state");
    assert_eq!(plan.task_queue.schema.criteria_field, "notes");
    assert_eq!(plan.task_queue.on_closed_task, AuditLevel::Warn);
    assert_eq!(
        plan.task_queue.on_missing_removal_criteria,
        AuditLevel::Warn
    );
    assert_eq!(plan.task_queue.require_task_for_rules, vec!["arch/*"]);
    assert!(plan.task_queue.require_task_on_ignore);
    assert_eq!(plan.task_queue.on_missing_source, AuditLevel::Warn);

    let rows = run_task_queue_resolvers(&TaskResolverRequest {
        repo_root: dir.path(),
        plan: &plan,
        pack_source: &BuiltinPackSource,
        sources: &plan.task_queue.effective_sources(),
        budget: Phase2Budget::default(),
    })
    .expect("run task resolver");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "T-7");
    assert_eq!(rows[0].status, "active");
    assert_eq!(rows[0].criteria_text, "remove skip for arch/layers");
}

#[test]
fn configure_task_queue_accepts_flat_schema_and_empty_tables() {
    let dir = temp_repo(
        "configure-task-queue",
        indoc! {r#"
            configure "task_queue" {
              sources = { "queue.json" },
              id_field = "key",
              status_field = "state",
              open_statuses = { "active" },
              require_task_for_rules = {},
            }
        "#},
    );
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("configure task_queue plan");
    assert!(plan.task_queue.is_enabled());
    assert_eq!(plan.task_queue.schema.id_field, "key");
    assert_eq!(plan.task_queue.schema.status_field, "state");
    assert!(plan.task_queue.schema.is_open_status("active"));
    assert_eq!(plan.task_queue.require_task_for_rules, Vec::<String>::new());
    let _ = fs::remove_dir_all(&dir);
}

#[rstest]
#[case::unknown_key("task_queue { nope = true }")]
#[case::unknown_schema_key(r#"task_queue { schema = { bogus = "x" } }"#)]
#[case::bad_audit(r#"task_queue { on_closed_task = "fatal" }"#)]
#[case::empty_source(r#"task_queue { sources = { "" } }"#)]
fn task_queue_block_rejects_invalid_settings(#[case] luau: &str) {
    let dir = temp_repo("invalid-tq", luau);
    let result = evaluate_plan(&dir, &BuiltinPackSource);
    let _ = fs::remove_dir_all(&dir);
    assert!(
        result.is_err(),
        "invalid task_queue config must fail: {luau}"
    );
}

#[test]
fn grammars_block_and_configure_parse_target_maps_and_empty_tables() {
    let dir = SandboxDir::new("grammars-ok");
    let _ = dir.stage_fixture("grammars_init.luau", ".kiban/init.luau");

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource).expect("grammars plan");
    let resolved = plan
        .resolve_grammars_config(&GrammarsCliOverrides::default())
        .expect("resolved grammars");
    assert_eq!(resolved.search_paths, vec![".kiban/grammars"]);
    assert_eq!(resolved.on_missing, AuditLevel::Warn);
    assert_eq!(resolved.on_abi_mismatch, AuditLevel::Error);
    assert!(!resolved.disable_dynamic);

    let sql = resolved.dynamic.get("sql").expect("sql dynamic entry");
    assert_eq!(
        sql.library,
        GrammarLibrarySpec::Targets(
            [
                (
                    "darwin_arm64".to_owned(),
                    "libtree_sitter_sql.dylib".to_owned()
                ),
                ("linux_x64".to_owned(), "libtree_sitter_sql.so".to_owned()),
            ]
            .into_iter()
            .collect()
        )
    );
    assert_eq!(sql.effective_symbol("sql"), "tree_sitter_sql");
    assert_eq!(sql.extensions, vec!["sql"]);
    assert!(sql.filenames.is_empty(), "empty Luau table for filenames");
    assert_eq!(sql.statement_containers, vec!["program", "statement"]);
    assert_eq!(sql.comment_prefixes, vec!["--"]);
    assert_eq!(sql.delimiters, vec![",", ";"]);
    assert_eq!(sql.ignored_nodes, vec!["comment"]);
    assert_eq!(sql.skipped_nodes, vec!["import_statement"]);

    let cfg_dir = temp_repo(
        "configure-grammars",
        indoc! {r#"
            configure "grammars" {
              search_paths = { "/opt/ts" },
              on_missing = "ignore",
              dynamic = {
                zig = {
                  library = "libtree_sitter_zig.so",
                  symbol = "tree_sitter_zig_custom",
                  extensions = { "zig" },
                },
              },
            }
        "#},
    );
    let cfg_plan = evaluate_plan(&cfg_dir, &BuiltinPackSource).expect("configure grammars plan");
    let cfg_resolved = cfg_plan
        .resolve_grammars_config(&GrammarsCliOverrides::default())
        .expect("resolved configure grammars");
    assert_eq!(cfg_resolved.search_paths, vec!["/opt/ts"]);
    assert_eq!(cfg_resolved.on_missing, AuditLevel::Ignore);
    let zig = cfg_resolved.dynamic.get("zig").expect("zig dynamic entry");
    assert_eq!(zig.effective_symbol("zig"), "tree_sitter_zig_custom");
    let _ = fs::remove_dir_all(&cfg_dir);
}

#[rstest]
#[case::bad_sha(r#"grammars { dynamic = { sql = { library = "a.so", sha256 = "not-hex" } } }"#)]
#[case::unknown_field("grammars { bogus = true }")]
#[case::bad_on_missing(r#"grammars { on_missing = "fatal" }"#)]
fn grammars_block_rejects_invalid_config(#[case] luau: &str) {
    let dir = temp_repo("grammars-bad", luau);
    let result = evaluate_plan(&dir, &BuiltinPackSource);
    let _ = fs::remove_dir_all(&dir);
    assert!(result.is_err(), "invalid grammars config must fail: {luau}");
}
