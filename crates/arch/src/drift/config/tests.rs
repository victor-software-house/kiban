use kiban_core::{error::KibanError, plan::Severity};
use rstest::rstest;
use serde_json::{Value as JsonValue, json};

use super::{CustomResourceRule, DriftConfig};

#[test]
fn from_json_override_parses_valid_config_and_custom_resources() {
    let cfg = DriftConfig::from_json_override(&json!({
        "enabled": false,
        "include_tests": true,
        "include_usage_position": true,
        "ignore_callees": ["custom_noop"],
        "min_sites": 3,
        "dominant_ratio": 0.9,
        "distance_threshold": 0.25,
        "cardinality_epsilon": 1e-3,
        "severity": "error",
        "axis_min_peers": 4,
        "sibling_min_peers": 5,
        "name_similarity_boost": 0.75,
        "transitive_guard_hops": 3,
        "impl_symmetry_min_peers": 4,
        "error_cleanup_min_peers": 0,
        "custom_resources": [
            {
                "tag_prefix": "queue:",
                "call_names": ["enqueue", "publish"],
                "default_name": "default"
            }
        ]
    }))
    .expect("valid drift override");

    assert!(!cfg.enabled, "enabled override");
    assert!(cfg.include_tests, "include_tests override");
    assert!(
        cfg.include_usage_position,
        "include_usage_position override"
    );
    assert_eq!(
        cfg.ignore_callees,
        vec!["custom_noop".to_owned()],
        "ignore_callees override"
    );
    assert_eq!(cfg.min_sites, 3, "min_sites override");
    assert_eq!(
        cfg.dominant_ratio.to_bits(),
        0.9_f64.to_bits(),
        "dominant_ratio override"
    );
    assert_eq!(
        cfg.distance_threshold.to_bits(),
        0.25_f64.to_bits(),
        "distance_threshold override"
    );
    assert_eq!(cfg.severity, Severity::Error, "severity override");
    assert_eq!(cfg.axis_min_peers, 4, "axis_min_peers override");
    assert_eq!(cfg.sibling_min_peers, 5, "sibling_min_peers override");
    assert_eq!(
        cfg.transitive_guard_hops, 3,
        "transitive_guard_hops override"
    );
    assert_eq!(
        cfg.impl_symmetry_min_peers, 4,
        "impl_symmetry_min_peers override"
    );
    assert_eq!(
        cfg.error_cleanup_min_peers, 0,
        "error_cleanup_min_peers disable override"
    );
    assert_eq!(
        cfg.custom_resources,
        vec![CustomResourceRule {
            tag_prefix: "queue:".to_owned(),
            call_names: vec!["enqueue".to_owned(), "publish".to_owned()],
            default_name: Some("default".to_owned()),
        }],
        "custom_resources override"
    );
}

#[test]
fn from_json_override_rejects_non_object_and_bad_json_shape() {
    let non_obj = DriftConfig::from_json_override(&json!(["bad"]))
        .expect_err("non-object drift override must fail");
    let KibanError::Plan(msg) = non_obj else {
        panic!("expected Plan error, got {non_obj:?}");
    };
    assert_eq!(
        msg, "`intent_drift` override must be a table",
        "non-object message"
    );

    let bad_type = DriftConfig::from_json_override(&json!({"min_sites": "five"}))
        .expect_err("wrong type must fail");
    let KibanError::Parse { format, detail } = bad_type else {
        panic!("expected Parse error, got {bad_type:?}");
    };
    assert_eq!(format, "intent_drift override", "parse format label");
    assert!(!detail.is_empty(), "parse detail non-empty");

    let cleared = DriftConfig::from_json_override(&json!({
        "ignore_callees": {},
        "custom_resources": {}
    }))
    .expect("empty Luau tables must clear list fields");
    assert!(cleared.ignore_callees.is_empty(), "ignore_callees cleared");
    assert!(
        cleared.custom_resources.is_empty(),
        "custom_resources cleared"
    );

    assert!(
        DriftConfig::from_json_override(&json!({"ignore_callees": {"bad": 1}})).is_err(),
        "non-empty object must still fail list deserialization"
    );
}

#[rstest]
#[case::min_sites_too_small(
    r#"{"min_sites": 1}"#,
    "intent_drift.min_sites",
    "1",
    "must be an integer >= 2"
)]
#[case::dominant_ratio_at_half(
    r#"{"dominant_ratio": 0.5}"#,
    "intent_drift.dominant_ratio",
    "0.5",
    "must be in (0.5, 1.0]"
)]
#[case::dominant_ratio_above_one(
    r#"{"dominant_ratio": 1.1}"#,
    "intent_drift.dominant_ratio",
    "1.1",
    "must be in (0.5, 1.0]"
)]
#[case::distance_threshold_negative(
    r#"{"distance_threshold": -0.1}"#,
    "intent_drift.distance_threshold",
    "-0.1",
    "must be in [0.0, 1.0]"
)]
#[case::distance_threshold_above_one(
    r#"{"distance_threshold": 1.5}"#,
    "intent_drift.distance_threshold",
    "1.5",
    "must be in [0.0, 1.0]"
)]
#[case::axis_min_peers_too_small(
    r#"{"axis_min_peers": 1}"#,
    "intent_drift.axis_min_peers",
    "1",
    "must be an integer >= 2"
)]
#[case::sibling_min_peers_too_small(
    r#"{"sibling_min_peers": 1}"#,
    "intent_drift.sibling_min_peers",
    "1",
    "must be an integer >= 2"
)]
#[case::transitive_guard_hops_too_large(
    r#"{"transitive_guard_hops": 5}"#,
    "intent_drift.transitive_guard_hops",
    "5",
    "must be in 0..=4"
)]
#[case::impl_symmetry_min_peers_one(
    r#"{"impl_symmetry_min_peers": 1}"#,
    "intent_drift.impl_symmetry_min_peers",
    "1",
    "must be 0 (disabled) or >= 2"
)]
#[case::error_cleanup_min_peers_one(
    r#"{"error_cleanup_min_peers": 1}"#,
    "intent_drift.error_cleanup_min_peers",
    "1",
    "must be 0 (disabled) or >= 2"
)]
fn from_json_override_rejects_out_of_range_bounds(
    #[case] input: &str,
    #[case] expected_name: &str,
    #[case] expected_actual: &str,
    #[case] expected_constraint: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = DriftConfig::from_json_override(&val).expect_err("out of range drift value");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = err
    else {
        panic!("expected OutOfRange, got {err:?}");
    };
    assert_eq!(name, expected_name, "range name");
    assert_eq!(actual, expected_actual, "range actual");
    assert_eq!(constraint, expected_constraint, "range constraint");
}
