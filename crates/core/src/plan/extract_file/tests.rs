use rstest::rstest;
use serde_json::{Value, json};

use super::{BoundaryEnforcement, ExtractToFileConfig, ReexportPolicy, VisibilityPromotion};
use crate::{error::KibanError, plan::Plan};

#[test]
fn defaults_match_spec_contract() {
    let cfg = ExtractToFileConfig::default();
    assert!(cfg.preserve_headers, "preserve_headers defaults to true");
    assert_eq!(cfg.reexport_at_origin, ReexportPolicy::Never);
    assert_eq!(cfg.visibility_promotion, VisibilityPromotion::Minimal);
    assert!(cfg.update_callers, "update_callers defaults to true");
    assert_eq!(cfg.enforce_boundaries, BoundaryEnforcement::Error);
    assert!(
        cfg.allow_existing_target,
        "allow_existing_target defaults to true"
    );
    let go_pats = cfg.patterns_for_language("go");
    assert_eq!(
        go_pats,
        vec![
            "^#!",
            "SPDX-License-Identifier",
            "(?i)\\bcopyright\\b",
            "(?i)\\blicense\\b",
            "^//go:build\\b",
            "^//\\s*\\+build\\b",
        ],
        "go default header patterns combine shared and go-specific entries"
    );
}

#[rstest]
#[case::never("never", ReexportPolicy::Never)]
#[case::public_only("public_only", ReexportPolicy::PublicOnly)]
#[case::always("always", ReexportPolicy::Always)]
fn reexport_policy_parses_literals(#[case] raw: &str, #[case] expected: ReexportPolicy) {
    assert_eq!(ReexportPolicy::parse(raw).expect("valid"), expected);
}

#[rstest]
#[case::minimal("minimal", VisibilityPromotion::Minimal)]
#[case::none("none", VisibilityPromotion::None)]
fn visibility_promotion_parses_literals(#[case] raw: &str, #[case] expected: VisibilityPromotion) {
    assert_eq!(VisibilityPromotion::parse(raw).expect("valid"), expected);
}

#[rstest]
#[case::error("error", BoundaryEnforcement::Error)]
#[case::warn("warn", BoundaryEnforcement::Warn)]
#[case::warning("warning", BoundaryEnforcement::Warn)]
#[case::ignore("ignore", BoundaryEnforcement::Ignore)]
#[case::off("off", BoundaryEnforcement::Ignore)]
fn boundary_enforcement_parses_literals(#[case] raw: &str, #[case] expected: BoundaryEnforcement) {
    assert_eq!(BoundaryEnforcement::parse(raw).expect("valid"), expected);
}

#[test]
fn plan_resolves_nested_and_dotted_overrides() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "refactor".to_owned(),
        json!({
            "roi_multiplier": 1.5,
            "extract_to_file": {
                "preserve_headers": false,
                "header_patterns": {
                    "rust": ["^#!\\[", "^// Copyright"]
                },
                "reexport_at_origin": "public_only",
                "visibility_promotion": "none",
                "update_callers": false,
                "enforce_boundaries": "warn",
                "allow_existing_target": false
            }
        }),
    );

    let cfg = plan
        .resolve_extract_to_file_config()
        .expect("resolve nested refactor.extract_to_file");
    assert!(!cfg.preserve_headers);
    assert_eq!(cfg.reexport_at_origin, ReexportPolicy::PublicOnly);
    assert_eq!(cfg.visibility_promotion, VisibilityPromotion::None);
    assert!(!cfg.update_callers);
    assert_eq!(cfg.enforce_boundaries, BoundaryEnforcement::Warn);
    assert!(!cfg.allow_existing_target);
    assert!(cfg.patterns_for_language("rust").contains(&"^// Copyright"));

    // Dotted keys beat nested keys.
    plan.overrides.insert(
        "refactor.extract_to_file".to_owned(),
        json!({
            "preserve_headers": true,
            "header_patterns": ["^// CustomHeader"],
            "enforce_boundaries": "ignore"
        }),
    );
    let layered = plan
        .resolve_extract_to_file_config()
        .expect("resolve dotted override");
    assert!(layered.preserve_headers);
    assert_eq!(layered.enforce_boundaries, BoundaryEnforcement::Ignore);
    assert_eq!(
        layered.header_patterns.get("*").map(Vec::as_slice),
        Some(&["^// CustomHeader".to_owned()][..])
    );
}

#[rstest]
#[case::non_object(json!(123))]
#[case::unknown_key(json!({ "bogus": true }))]
#[case::bad_preserve_headers(json!({ "preserve_headers": "yes" }))]
#[case::bad_reexport(json!({ "reexport_at_origin": "sometimes" }))]
#[case::bad_visibility(json!({ "visibility_promotion": "public" }))]
#[case::bad_boundaries(json!({ "enforce_boundaries": "strict" }))]
#[case::bad_header_patterns_type(json!({ "header_patterns": 42 }))]
#[case::bad_header_patterns_entry(json!({ "header_patterns": [123] }))]
fn rejects_invalid_json_overrides(#[case] raw: Value) {
    let mut cfg = ExtractToFileConfig::default();
    let err = cfg
        .apply_json_override(&raw)
        .expect_err("invalid override must fail");
    assert!(matches!(
        err,
        KibanError::InvalidOption {
            section: _,
            key: _,
            reason: _,
        } | KibanError::UnknownOption { section: _, key: _ }
            | KibanError::InvalidSetting {
                name: _,
                given: _,
                expected: _,
            }
    ));
}
