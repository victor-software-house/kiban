use kiban_core::plan::{Plan, Severity};
use rstest::rstest;
use serde_json::{Value, json};

use super::ArchConfig;

#[test]
fn arch_config_parses_all_sections_and_rejects_unknown_keys() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "architecture".to_owned(),
        json!({
            "layers": [{
                "name": "core-stack",
                "layers": ["cli", "engine", "core"],
                "container": "crates",
                "ignore_imports": [["crates/core/a.rs", "crates/cli/b.rs"]],
                "because": "Core stays independent.",
                "severity": "error"
            }],
            "forbidden": [{
                "name": "no-ui-to-db",
                "from": ["src/ui/**"],
                "to": ["src/db/**"],
                "allow_indirect_imports": true,
                "ignore_imports": ["src/ui/seed.rs -> src/db/seed.rs"],
                "because": "UI reads through services.",
                "examples": {
                    "allow": ["src/service/a.rs -> src/db/b.rs"],
                    "deny": ["src/ui/a.rs -> src/db/b.rs"]
                }
            }],
            "independence": [{
                "name": "feature-slices",
                "modules": ["src/features/a/**", "src/features/b/**"],
                "slice_pattern": "src/features/([^/]+)/.*"
            }],
            "protected": [{
                "name": "auth-facade",
                "root": "src/auth",
                "facade": ["src/auth/mod.rs"],
                "ignore_imports": ["src/test.rs -> src/auth/internal.rs"],
                "because": "Use auth facade.",
                "severity": "warn"
            }],
            "required": [{
                "name": "handlers-log",
                "from": ["src/handlers/**"],
                "must_import": ["src/log.rs"],
                "because": "Handlers emit audit logs.",
                "severity": "warn"
            }],
            "on_stale_waiver": "warn",
            "detect_cycles": false,
            "acyclic_siblings": true,
            "layer_breaker_weight": 3.5,
            "cycle_severity": "off",
            "max_fan_in": null,
            "max_fan_out": 8,
            "max_fan_out_overrides": [{ "glob": "src/facade/**", "max_fan_out": 20 }],
            "enforce_sdp": true,
            "flag_disjoint_packages": true,
            "cargo_features": {
                "detect_cycles": true,
                "test_feature_patterns": ["test-*"],
                "severity": "warning"
            },
            "observed": { "enabled": true, "depth": 3, "severity": "error" },
            "diff_guard": {
                "enabled": true,
                "disable_patterns": ["#[allow("],
                "skipped_test_patterns": ["#[ignore]"],
                "guard_config_weakening": false,
                "severity": "ignore"
            },
            "require_evidence": true,
            "containment": {
                "on_idle": "warn",
                "rules": [{
                    "name": "nested-auth",
                    "code": "crates/auth/src/verify.rs#verify_*",
                    "not_in": ["crates/public/**"]
                }]
            },
            "line_anchor": {
                "enabled": false,
                "globs": ["docs/**/*.md"],
                "ignore": ["docs/archive/**"],
                "severity": "off"
            }
        }),
    );
    plan.overrides.insert(
        "containment".to_owned(),
        json!({
            "on_idle": "warn",
            "rules": [{
                "name": "auth-verifier",
                "code": "crates/auth/src/verify.rs#verify_*",
                "not_in": ["crates/public/**"],
                "allow": ["crates/auth/tests/**"],
                "tiers": [1, 2],
                "min_similarity": 0.90,
                "on_idle": "error",
                "because": "Keep token checks in crates/auth."
            }]
        }),
    );
    plan.overrides.insert(
        "docs/line-anchor".to_owned(),
        json!({
            "enabled": true,
            "globs": ["openspec/**/*.md"],
            "ignore": ["openspec/archive/**"],
            "severity": "warn"
        }),
    );

    let cfg = ArchConfig::from_plan(&plan).expect("parse valid arch config");
    assert_eq!(cfg.layers.len(), 1, "layer stack parsed");
    assert_eq!(cfg.forbidden.len(), 1, "forbidden rule parsed");
    assert_eq!(cfg.independence.len(), 1, "slice rule parsed");
    assert_eq!(cfg.protected.len(), 1, "protected rule parsed");
    assert_eq!(cfg.required.len(), 1, "required rule parsed");
    assert_eq!(cfg.on_stale_waiver, Severity::Warn, "stale waiver severity");
    assert!(!cfg.detect_cycles, "detect_cycles override");
    assert!(cfg.acyclic_siblings, "acyclic_siblings override");
    assert_eq!(cfg.cycle_severity, Severity::Off, "cycle_severity override");
    assert_eq!(cfg.max_fan_in, None, "null max_fan_in clears cap");
    assert_eq!(cfg.max_fan_out, Some(8), "global fan-out cap");
    assert_eq!(cfg.max_fan_out_overrides.len(), 1, "glob fan-out override");
    assert!(cfg.enforce_sdp, "SDP enabled");
    assert!(cfg.flag_disjoint_packages, "disjoint packages enabled");
    assert_eq!(
        cfg.cargo_features.severity,
        Severity::Warn,
        "cargo_features warning alias"
    );
    assert_eq!(
        cfg.diff_guard.severity,
        Severity::Off,
        "diff_guard ignore alias"
    );
    assert!(cfg.require_evidence, "require_evidence enabled");
    assert_eq!(cfg.observed.depth, 3, "observed depth");
    assert_eq!(cfg.containment.rules.len(), 1, "containment rule parsed");
    assert_eq!(
        cfg.containment.rules.first().map(|r| r.tiers.as_slice()),
        Some([1, 2].as_slice()),
        "containment tiers parsed"
    );
    assert_eq!(cfg.line_anchor.severity, Severity::Warn, "anchor severity");
    assert_eq!(cfg.line_anchor.ignore, vec!["openspec/archive/**"]);

    assert_eq!(cfg.layers[0].meta.name, "core-stack");
    assert_eq!(
        cfg.layers[0].meta.because.as_deref(),
        Some("Core stays independent.")
    );
    assert_eq!(cfg.layers[0].meta.severity, Severity::Error);
    assert_eq!(cfg.protected[0].meta.name, "auth-facade");
    assert_eq!(cfg.protected[0].meta.severity, Severity::Warn);
    assert_eq!(cfg.containment.rules[0].meta.name, "auth-verifier");
}

#[rstest]
#[case::shorthand_layers(json!({ "layers": ["cli", "core"] }))]
fn arch_config_accepts_shorthand_layers(#[case] raw: Value) {
    let mut plan = Plan::default();
    plan.overrides.insert("architecture".to_owned(), raw);
    let cfg = ArchConfig::from_plan(&plan).expect("parse shorthand layers");
    assert_eq!(cfg.layers.len(), 1);
    assert_eq!(cfg.layers[0].layers, vec!["cli", "core"]);
}

#[rstest]
#[case::unknown_arch_key("architecture", json!({ "bogus_key": true }))]
#[case::non_table_arch("architecture", json!("invalid"))]
#[case::bad_bool("architecture", json!({ "detect_cycles": "yes" }))]
#[case::bad_pos_f64_type("architecture", json!({ "layer_breaker_weight": "fast" }))]
#[case::non_positive_f64("architecture", json!({ "layer_breaker_weight": 0.0 }))]
#[case::bad_usize("architecture", json!({ "max_fan_in": -1 }))]
#[case::bad_severity_type("architecture", json!({ "cycle_severity": 42 }))]
#[case::bad_severity_value("architecture", json!({ "cycle_severity": "critical" }))]
#[case::bad_edge_pair("architecture", json!({ "forbidden": [{ "from": ["a"], "to": ["b"], "ignore_imports": ["not-an-edge"] }] }))]
#[case::unknown_cargo_key("architecture", json!({ "cargo_features": { "nope": true } }))]
#[case::unknown_observed_key("architecture", json!({ "observed": { "nope": true } }))]
#[case::unknown_diff_guard_key("architecture", json!({ "diff_guard": { "nope": true } }))]
#[case::unknown_containment_key("containment", json!({ "nope": true }))]
#[case::invalid_containment_tier("containment", json!({ "rules": [{ "code": "a.rs#f", "not_in": ["b/**"], "tiers": [9] }] }))]
#[case::unknown_line_anchor_key("docs/line-anchor", json!({ "nope": true }))]
fn arch_config_rejects_invalid_inputs(#[case] section: &str, #[case] raw: Value) {
    let mut plan = Plan::default();
    plan.overrides.insert(section.to_owned(), raw);
    assert!(
        ArchConfig::from_plan(&plan).is_err(),
        "invalid {section} input must fail"
    );
}
