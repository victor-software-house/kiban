use rstest::rstest;
use serde_json::json;

use super::{
    CheckSpec, ComponentSpec, LspPolicyConfig, OverlaySpec, Plan, PlanFilter, ProfileSpec,
    Severity, SizeBudgetOverride, TargetOs, ToolAdapterSpec,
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
