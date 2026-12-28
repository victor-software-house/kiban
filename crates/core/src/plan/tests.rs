use rstest::rstest;
use serde_json::{Value, json};

use super::{
    AuditLevel, CheckSpec, CoChangeAllowPair, ComponentSpec, DEFAULT_CO_CHANGE_WINDOW_COMMITS,
    DEFAULT_HEURISTIC_WINDOW_COMMITS, DEFAULT_MAX_FILES_PER_COMMIT, DEFAULT_MAX_REMAINING_REPORT,
    DEFAULT_MIN_CO_CHANGE_CONFIDENCE, DEFAULT_MIN_CO_CHANGE_COUNT, DEFAULT_MIN_HISTORY_COMMITS,
    DEFAULT_MIN_MIGRATED_SITES, DEFAULT_NESTED_IGNORE_FILENAME, DEFAULT_TASK_QUEUE_SOURCE,
    GuardToggle, HistoryCliOverrides, HistoryConfig, IgnoreConfig, LspPolicyConfig, MigrationRule,
    NestedIgnoreOverride, OverlaySpec, Plan, PlanFilter, ProfileSpec, Severity, SizeBudgetOverride,
    TargetOs, TaskQueueConfig, TaskQueueOverride, ToolAdapterSpec, validate_metadata_key,
    validate_nested_filename,
};
use crate::error::KibanError;

#[rstest]
#[case::error("error", Severity::Error)]
#[case::warn("warn", Severity::Warn)]
#[case::warning("warning", Severity::Warn)]
#[case::off("off", Severity::Off)]
fn severity_parses_known_literals(#[case] raw: &str, #[case] expected: Severity) {
    assert_eq!(
        Severity::parse(raw).expect("valid severity"),
        expected,
        "parsed severity"
    );
}

#[test]
fn severity_and_target_os_reject_invalid_strings() {
    let sev_err = Severity::parse("fatal").expect_err("invalid severity must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = sev_err
    else {
        panic!("expected InvalidSetting for severity, got {sev_err:?}");
    };
    assert_eq!(name, "severity", "severity setting name");
    assert_eq!(given, "fatal", "severity given");
    assert_eq!(
        expected, r#""error", "warn", or "off""#,
        "severity expected"
    );

    assert_eq!(
        TargetOs::parse("macos").expect("macos"),
        TargetOs::Macos,
        "macos parsed"
    );
    assert_eq!(
        TargetOs::parse("linux").expect("linux"),
        TargetOs::Linux,
        "linux parsed"
    );
    let os_err = TargetOs::parse("windows").expect_err("invalid os must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = os_err
    else {
        panic!("expected InvalidSetting for os, got {os_err:?}");
    };
    assert_eq!(name, "os", "os setting name");
    assert_eq!(given, "windows", "os given");
    assert_eq!(expected, r#""macos" or "linux""#, "os expected");
}

#[test]
fn resolve_lsp_policy_and_tiebreak_handle_valid_and_malformed_overrides() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "lsp".to_owned(),
        json!({
            "debounce_ms": 500,
            "skip_peers_on_syntax_error": false,
        }),
    );
    assert_eq!(
        plan.resolve_lsp_policy(),
        LspPolicyConfig {
            debounce_ms: 500,
            skip_peers_on_syntax_error: false,
        },
        "valid lsp policy override"
    );

    plan.overrides.insert(
        "lsp".to_owned(),
        json!({
            "debounce_ms": 420,
            "skip_peers_on_syntax_error": "invalid-bool",
        }),
    );
    assert_eq!(
        plan.resolve_lsp_policy(),
        LspPolicyConfig {
            debounce_ms: 420,
            skip_peers_on_syntax_error: true,
        },
        "best-effort merge keeps valid fields and falls back on bad ones"
    );

    plan.overrides.insert("lsp".to_owned(), json!("not-an-obj"));
    assert_eq!(
        plan.resolve_lsp_policy(),
        LspPolicyConfig::default(),
        "non-object lsp override falls back to defaults"
    );

    plan.overrides.insert(
        "baseline".to_owned(),
        json!({
            "dice_lcs_floor": 0.25,
            "line_weight": 0.7,
            "context_weight": 0.3,
        }),
    );
    let cfg = plan.resolve_tiebreak_config();
    assert_eq!(
        cfg.dice_lcs_floor.to_bits(),
        0.25_f64.to_bits(),
        "dice_lcs_floor"
    );
    assert_eq!(cfg.line_weight.to_bits(), 0.7_f64.to_bits(), "line_weight");
    assert_eq!(
        cfg.context_weight.to_bits(),
        0.3_f64.to_bits(),
        "context_weight"
    );
}

#[test]
fn resolve_size_budget_merges_overrides_and_rejects_bad_json() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "size-budget".to_owned(),
        json!({ "compressed_max_bytes": 1_000_000, "compression_level": 6 }),
    );
    plan.size_budget = Some(SizeBudgetOverride {
        compressed_max_bytes: Some(2_000_000),
        unpacked_max_bytes: None,
        compression_level: None,
        warn_ratio: None,
    });
    let resolved = plan.resolve_size_budget().expect("valid size budget");
    assert_eq!(
        resolved.compressed_max_bytes, 2_000_000,
        "direct size_budget wins over override"
    );
    assert_eq!(
        resolved.compression_level, 6,
        "override compression_level preserved"
    );

    plan.overrides.insert(
        "size-budget".to_owned(),
        json!({ "compressed_max_bytes": "huge" }),
    );
    let err = plan
        .resolve_size_budget()
        .expect_err("invalid size-budget override must fail");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse error, got {err:?}");
    };
    assert_eq!(format, "size-budget override", "parse format");
    assert!(!detail.is_empty(), "parse detail non-empty");
}

#[derive(Clone, Copy)]
enum CallbackMode {
    WithRun,
    CmdOnly,
}

fn check_spec(
    id: &str,
    os: Option<TargetOs>,
    glob: Option<&str>,
    tool: &str,
    mode: CallbackMode,
) -> CheckSpec {
    CheckSpec {
        id: id.to_owned(),
        os,
        globs: glob.map_or_else(Vec::new, |g| vec![g.to_owned()]),
        tools: vec![tool.to_owned()],
        cmd: Vec::new(),
        has_run: matches!(mode, CallbackMode::WithRun),
        has_fix: false,
        defined_in: ".kiban/init.luau".to_owned(),
    }
}

fn sample_plan() -> Plan {
    let mut plan = Plan::default();
    plan.disabled.insert("disabled-check".to_owned());
    plan.disabled.insert("disabled-tool".to_owned());
    plan.components.push(ComponentSpec {
        name: "cli".to_owned(),
        path: "crates/cli".to_owned(),
        packs: Vec::new(),
        defined_in: ".kiban/init.luau".to_owned(),
    });
    plan.checks = vec![
        check_spec(
            "linux-check",
            Some(TargetOs::Linux),
            Some("crates/cli/**/*.rs"),
            "clippy",
            CallbackMode::WithRun,
        ),
        check_spec(
            "macos-check",
            Some(TargetOs::Macos),
            Some("crates/cli/**/*.rs"),
            "xcode",
            CallbackMode::WithRun,
        ),
        check_spec(
            "other-comp",
            None,
            Some("crates/core/**/*.rs"),
            "other-bin",
            CallbackMode::CmdOnly,
        ),
        check_spec("disabled-check", None, None, "never", CallbackMode::WithRun),
    ];
    plan.tools = vec![
        ToolAdapterSpec {
            id: "typos".to_owned(),
            bin: "typos".to_owned(),
            globs: vec!["**/*.rs".to_owned()],
            defined_in: ".kiban/init.luau".to_owned(),
        },
        ToolAdapterSpec {
            id: "core-only".to_owned(),
            bin: "core-tool".to_owned(),
            globs: vec!["crates/core/**/*.rs".to_owned()],
            defined_in: ".kiban/init.luau".to_owned(),
        },
        ToolAdapterSpec {
            id: "disabled-tool".to_owned(),
            bin: "disabled-bin".to_owned(),
            globs: Vec::new(),
            defined_in: ".kiban/init.luau".to_owned(),
        },
    ];
    plan.profiles.insert(
        "ci".to_owned(),
        ProfileSpec {
            name: "ci".to_owned(),
            os: Some(TargetOs::Linux),
            format: None,
            run: vec!["linux-check".to_owned(), "lint".to_owned()],
        },
    );
    plan.profiles.insert(
        "all".to_owned(),
        ProfileSpec {
            name: "all".to_owned(),
            os: None,
            format: None,
            run: vec!["all".to_owned()],
        },
    );
    plan.overlays.insert(
        "extra".to_owned(),
        OverlaySpec {
            name: "extra".to_owned(),
            disable: vec!["typos".to_owned()],
            run: vec!["macos-check".to_owned()],
        },
    );
    plan.overlays.insert(
        "unrestrict".to_owned(),
        OverlaySpec {
            name: "unrestrict".to_owned(),
            disable: Vec::new(),
            run: vec!["all".to_owned()],
        },
    );
    plan
}

#[test]
fn active_callback_checks_and_required_tools_filter_correctly() {
    let plan = sample_plan();
    let linux_cbs: Vec<&str> = plan
        .active_callback_checks(Some(TargetOs::Linux))
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(linux_cbs, vec!["linux-check"], "only linux active callback");

    let ci_tools = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: Some("cli".to_owned()),
            overlay: None,
            host_os: Some(TargetOs::Linux),
        })
        .expect("ci tools");
    assert_eq!(ci_tools, vec!["clippy", "typos"], "ci linux cli tools");

    let os_mismatch = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: None,
            overlay: None,
            host_os: Some(TargetOs::Macos),
        })
        .expect("profile OS mismatch returns empty");
    assert!(os_mismatch.is_empty(), "mismatched profile OS yields empty");

    let with_overlay = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: Some("cli".to_owned()),
            overlay: Some("extra".to_owned()),
            host_os: Some(TargetOs::Linux),
        })
        .expect("overlay disables typos");
    assert_eq!(with_overlay, vec!["clippy"], "overlay disabled typos");

    let all_overlay = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: None,
            overlay: Some("unrestrict".to_owned()),
            host_os: Some(TargetOs::Linux),
        })
        .expect("overlay run=all selects all linux tools");
    assert_eq!(
        all_overlay,
        vec!["clippy", "core-tool", "other-bin", "typos"],
        "overlay all includes every non-disabled linux tool"
    );

    let all_profile = plan
        .required_tools(&PlanFilter {
            profile: Some("all".to_owned()),
            component: None,
            overlay: None,
            host_os: None,
        })
        .expect("all profile without host_os");
    assert_eq!(
        all_profile,
        vec!["clippy", "core-tool", "other-bin", "typos", "xcode"],
        "all profile includes every non-disabled check and adapter"
    );
}

#[rstest]
#[case::unknown_overlay(
    PlanFilter { overlay: Some("missing".to_owned()), ..PlanFilter::default() },
    "overlay",
    "missing"
)]
#[case::unknown_component(
    PlanFilter { component: Some("missing".to_owned()), ..PlanFilter::default() },
    "component",
    "missing"
)]
#[case::unknown_profile(
    PlanFilter { profile: Some("missing".to_owned()), ..PlanFilter::default() },
    "profile",
    "missing"
)]
fn required_tools_rejects_unknown_references(
    #[case] filter: PlanFilter,
    #[case] expected_category: &str,
    #[case] expected_name: &str,
) {
    let plan = sample_plan();
    let err = plan
        .required_tools(&filter)
        .expect_err("unknown filter reference must fail");
    let KibanError::UnknownReference { category, name } = err else {
        panic!("expected UnknownReference, got {err:?}");
    };
    assert_eq!(category, expected_category, "reference category");
    assert_eq!(name, expected_name, "reference name");
}

#[test]
fn history_config_defaults() {
    let plan = Plan::default();
    let defaults = plan.resolve_history_config().expect("default history cfg");
    assert!(!defaults.co_change.enabled, "co_change defaults off");
    assert_eq!(defaults.co_change.severity, AuditLevel::Warn, "warn");
    assert_eq!(
        defaults.co_change.window_commits, DEFAULT_CO_CHANGE_WINDOW_COMMITS,
        "window_commits default"
    );
    assert_eq!(
        defaults.co_change.min_history_commits, DEFAULT_MIN_HISTORY_COMMITS,
        "min_history_commits default"
    );
    assert_eq!(
        defaults.co_change.max_files_per_commit, DEFAULT_MAX_FILES_PER_COMMIT,
        "max_files_per_commit default"
    );
    assert_eq!(
        defaults.co_change.min_co_change_count, DEFAULT_MIN_CO_CHANGE_COUNT,
        "min_co_change_count default"
    );
    assert_eq!(
        defaults.co_change.min_confidence.to_bits(),
        DEFAULT_MIN_CO_CHANGE_CONFIDENCE.to_bits(),
        "min_confidence default"
    );
    assert_eq!(
        defaults.co_change.decay_half_life_commits, None,
        "decay default None"
    );
    assert!(!defaults.migrations.enabled, "migrations defaults off");
    assert_eq!(defaults.migrations.severity, AuditLevel::Warn, "warn");
    assert!(
        !defaults.migrations.heuristic_enabled,
        "heuristic defaults off"
    );
    assert_eq!(
        defaults.migrations.heuristic_window_commits, DEFAULT_HEURISTIC_WINDOW_COMMITS,
        "heuristic window default"
    );
    assert_eq!(
        defaults.migrations.min_migrated_sites, DEFAULT_MIN_MIGRATED_SITES,
        "min_migrated_sites default"
    );
    assert_eq!(
        defaults.migrations.max_remaining_report, DEFAULT_MAX_REMAINING_REPORT,
        "max_remaining_report default"
    );
    assert_eq!(
        defaults.on_shallow_history,
        AuditLevel::Warn,
        "on_shallow_history default"
    );
}

#[test]
fn history_config_overrides_and_cli_precedence() {
    let mut custom_plan = Plan::default();
    custom_plan.overrides.insert(
        "history".to_owned(),
        json!({
            "on_shallow_history": "error",
            "co_change": {
                "enabled": true,
                "severity": "error",
                "window_commits": 250,
                "min_history_commits": 10,
                "max_files_per_commit": 25,
                "min_co_change_count": 3,
                "min_confidence": 0.80,
                "decay_half_life_commits": 50,
                "ignore_paths": {},
                "allow_pairs": [
                    { "a": "Cargo.toml", "b": "README.md", "reason": "independent edits" }
                ],
            },
            "migrations": {
                "enabled": true,
                "severity": "ignore",
                "heuristic_enabled": true,
                "heuristic_window_commits": 30,
                "min_migrated_sites": 2,
                "max_remaining_report": 10,
                "rules": [
                    { "from": "legacy_parse", "to": "parse_v2" }
                ],
            },
        }),
    );

    let mut resolved = custom_plan
        .resolve_history_config()
        .expect("custom history config");
    assert_eq!(resolved.on_shallow_history, AuditLevel::Error, "shallow");
    assert!(resolved.co_change.enabled, "co_change enabled");
    assert_eq!(resolved.co_change.window_commits, 250, "window");
    assert_eq!(
        resolved.co_change.decay_half_life_commits,
        Some(50),
        "decay"
    );
    assert!(
        resolved.co_change.ignore_paths.is_empty(),
        "empty Luau table"
    );
    assert_eq!(
        resolved.co_change.allow_pairs,
        vec![CoChangeAllowPair {
            a: "Cargo.toml".to_owned(),
            b: "README.md".to_owned(),
            reason: Some("independent edits".to_owned()),
        }],
        "allow_pairs parsed"
    );
    assert_eq!(
        resolved.migrations.rules,
        vec![MigrationRule {
            from: "legacy_parse".to_owned(),
            to: "parse_v2".to_owned(),
            allow_remaining: 0,
            scope: "**".to_owned(),
            reason: None,
        }],
        "migration rule defaults applied"
    );

    resolved
        .apply_cli_overrides(HistoryCliOverrides {
            co_change: GuardToggle::ForceOff,
            co_change_window: Some(120),
            migration_guard: GuardToggle::ForceOff,
        })
        .expect("CLI overrides applied");
    assert!(!resolved.co_change.enabled, "CLI ForceOff wins");
    assert_eq!(resolved.co_change.window_commits, 120, "CLI window wins");
    assert!(!resolved.migrations.enabled, "CLI ForceOff wins");
}

#[rstest]
#[case::zero_window(json!({"co_change": {"window_commits": 0}}))]
#[case::zero_min_history(json!({"co_change": {"min_history_commits": 0}}))]
#[case::zero_max_files(json!({"co_change": {"max_files_per_commit": 0}}))]
#[case::zero_min_count(json!({"co_change": {"min_co_change_count": 0}}))]
#[case::confidence_zero(json!({"co_change": {"min_confidence": 0.0}}))]
#[case::confidence_above_one(json!({"co_change": {"min_confidence": 1.1}}))]
#[case::zero_decay(json!({"co_change": {"decay_half_life_commits": 0}}))]
#[case::empty_allow_pair(json!({"co_change": {"allow_pairs": [{"a": "", "b": "README.md"}]}}))]
#[case::empty_migration_from(json!({"migrations": {"rules": [{"from": "", "to": "v2"}]}}))]
#[case::zero_heuristic_window(json!({"migrations": {"heuristic_window_commits": 0}}))]
#[case::zero_min_migrated(json!({"migrations": {"min_migrated_sites": 0}}))]
#[case::zero_max_remaining(json!({"migrations": {"max_remaining_report": 0}}))]
#[case::unknown_key(json!({"unknown_knob": true}))]
#[case::non_object(json!("bad"))]
fn history_config_rejects_invalid_settings(#[case] payload: Value) {
    assert!(
        HistoryConfig::from_json_override(&payload).is_err(),
        "invalid history config must fail: {payload}"
    );
}

#[test]
fn ignore_config_nested_defaults_and_overrides_work() {
    let mut cfg = IgnoreConfig::default();
    assert!(cfg.nested_enabled, "nested walking defaults to enabled");
    assert_eq!(
        cfg.nested_filename, DEFAULT_NESTED_IGNORE_FILENAME,
        "default nested filename is .kibanignore"
    );
    assert_eq!(cfg.max_nested_depth, None, "default depth is unlimited");
    assert_eq!(
        cfg.nested_metadata_keys,
        vec!["reason", "task", "on-unused"],
        "default metadata keys"
    );
    assert_eq!(
        cfg.effective_nested_on_unused(),
        AuditLevel::Warn,
        "nested unused inherits root warn default"
    );
    assert_eq!(
        cfg.effective_nested_on_missing_reason(),
        AuditLevel::Warn,
        "nested missing reason inherits root warn default"
    );

    cfg.on_unused_ignore = AuditLevel::Error;
    cfg.on_missing_reason = AuditLevel::Error;
    assert_eq!(
        cfg.effective_nested_on_unused(),
        AuditLevel::Error,
        "inherits updated root unused level"
    );
    cfg.nested_on_unused = Some(AuditLevel::Ignore);
    assert_eq!(
        cfg.effective_nested_on_unused(),
        AuditLevel::Ignore,
        "explicit nested_on_unused overrides root"
    );

    cfg.apply_nested_override(&NestedIgnoreOverride {
        enabled: Some(false),
        filename: Some(".lintignore".to_owned()),
        max_depth: Some(3),
    });
    assert!(!cfg.nested_enabled, "CLI disable wins");
    assert_eq!(cfg.nested_filename, ".lintignore", "CLI filename wins");
    assert_eq!(cfg.max_nested_depth, Some(3), "CLI max_depth wins");
}

#[rstest]
#[case::default_name(".kibanignore", true)]
#[case::custom_name(".lintignore", true)]
#[case::plain_name("kiban.ignore", true)]
#[case::empty("", false)]
#[case::whitespace("  ", false)]
#[case::dot(".", false)]
#[case::parent("..", false)]
#[case::slash("sub/.kibanignore", false)]
#[case::backslash(r"sub\.kibanignore", false)]
#[case::leading_space(" .kibanignore", false)]
fn nested_filename_validation(#[case] raw: &str, #[case] ok: bool) {
    assert_eq!(
        validate_nested_filename(raw).is_ok(),
        ok,
        "filename validation for {raw:?}"
    );
}

#[rstest]
#[case::reason("reason", Some("reason"))]
#[case::mixed_case("On-Unused", Some("on-unused"))]
#[case::underscore("owner_team", Some("owner_team"))]
#[case::empty("", None)]
#[case::leading_digit("1tag", None)]
#[case::contains_colon("bad:key", None)]
#[case::contains_space("bad key", None)]
fn metadata_key_validation(#[case] raw: &str, #[case] expected: Option<&str>) {
    assert_eq!(
        validate_metadata_key(raw).ok().as_deref(),
        expected,
        "metadata key validation for {raw:?}"
    );
}

#[test]
fn task_queue_config_defaults_custom_schema_and_empty_luau_tables() {
    let defaults = TaskQueueConfig::default();
    assert!(!defaults.is_enabled(), "disabled by default");
    assert_eq!(
        defaults.effective_sources(),
        vec![DEFAULT_TASK_QUEUE_SOURCE],
        "default source path"
    );
    assert_eq!(defaults.on_unknown_task, AuditLevel::Error);
    assert_eq!(defaults.on_closed_task, AuditLevel::Error);
    assert_eq!(defaults.on_missing_removal_criteria, AuditLevel::Ignore);
    assert_eq!(defaults.on_missing_source, AuditLevel::Error);
    assert!(defaults.schema.is_open_status("open"));
    assert!(defaults.schema.is_open_status("IN_PROGRESS"));
    assert!(!defaults.schema.is_open_status("done"));
    assert!(!defaults.schema.is_open_status("unknown_state"));

    let mut cfg = TaskQueueConfig::default();
    cfg.apply_json_override(&json!({
        "sources": ["queue.json"],
        "schema": {
            "items_path": "sprint.items",
            "id_field": "key",
            "status_field": "state",
            "criteria_field": "removal",
            "open_statuses": ["active"],
            "closed_statuses": {},
        },
        "on_missing_removal_criteria": "warn",
        "require_task_for_rules": {},
        "require_task_on_ignore": true,
    }))
    .expect("valid custom task_queue override with empty Luau tables");

    assert!(
        cfg.is_enabled(),
        "setting sources auto-enables task_queue when enabled is unset"
    );
    assert_eq!(cfg.effective_sources(), vec!["queue.json"]);
    assert_eq!(cfg.schema.items_path.as_deref(), Some("sprint.items"));
    assert_eq!(cfg.schema.id_field, "key");
    assert_eq!(cfg.schema.status_field, "state");
    assert_eq!(cfg.schema.criteria_field, "removal");
    assert!(cfg.schema.is_open_status("active"));
    assert!(!cfg.schema.is_open_status("open"));
    assert_eq!(cfg.schema.closed_statuses, Vec::<String>::new());
    assert_eq!(cfg.require_task_for_rules, Vec::<String>::new());
    assert!(cfg.require_task_on_ignore);

    cfg.apply_cli_override(&TaskQueueOverride {
        toggle: GuardToggle::ForceOff,
        sources: vec!["override.yaml".to_owned()],
    })
    .expect("CLI ForceOff override");
    assert!(!cfg.is_enabled(), "--no-task-queue disables task_queue");
    assert_eq!(cfg.effective_sources(), vec!["override.yaml"]);
}

#[rstest]
#[case::unknown_key(json!({"unknown_field": true}))]
#[case::non_empty_table_as_vec(json!({"sources": {"bad": "map"}}))]
#[case::empty_source(json!({"sources": ["  "]}))]
#[case::empty_id_field(json!({"schema": {"id_field": ""}}))]
#[case::empty_rule_glob(json!({"require_task_for_rules": [""]}))]
#[case::non_object(json!("bad"))]
fn task_queue_config_rejects_invalid_overrides(#[case] payload: Value) {
    let mut cfg = TaskQueueConfig::default();
    assert!(
        cfg.apply_json_override(&payload).is_err(),
        "invalid task_queue override must fail: {payload}"
    );
}

#[test]
fn task_queue_partial_overlay_preserves_prior_optional_fields() {
    let mut cfg = TaskQueueConfig::default();
    cfg.apply_json_override(&json!({
        "enabled": true,
        "sources": ["first.yaml"],
        "removal_criteria_pattern": "remove-after-v2",
    }))
    .expect("first task_queue overlay");

    cfg.apply_json_override(&json!({
        "on_closed_task": "warn",
        "id_field": "key",
    }))
    .expect("second partial overlay");

    assert_eq!(cfg.enabled, Some(true), "omitted enabled preserved");
    assert_eq!(
        cfg.sources.as_deref(),
        Some(&["first.yaml".to_owned()][..]),
        "omitted sources preserved"
    );
    assert_eq!(
        cfg.removal_criteria_pattern.as_deref(),
        Some("remove-after-v2"),
        "omitted removal_criteria_pattern preserved"
    );
    assert_eq!(cfg.on_closed_task, AuditLevel::Warn);
    assert_eq!(cfg.schema.id_field, "key");

    cfg.apply_json_override(&json!({
        "removal_criteria_pattern": "   ",
    }))
    .expect("blank pattern clears removal_criteria_pattern");
    assert_eq!(cfg.removal_criteria_pattern, None);
}
