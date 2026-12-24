use kiban_core::plan::Plan;
use rstest::rstest;
use serde_json::{Value, json};

use super::RefactorConfig;

#[test]
fn refactor_config_parses_luau_overrides_and_rejects_bad_keys() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "refactor".to_owned(),
        json!({
            "roi_multiplier": 1.25,
            "max_total_params": 7,
            "max_divergence_params": 4,
            "best_effort": false,
            "prune_dead_writes": false,
            "min_body_leaves": 4
        }),
    );

    let cfg = RefactorConfig::from_plan(&plan).expect("valid refactor overrides");
    assert!((cfg.roi_multiplier - 1.25).abs() < 1e-9, "custom roi");
    assert_eq!(cfg.max_total_params, 7, "custom total params");
    assert_eq!(cfg.max_divergence_params, 4, "custom divergence params");
    assert!(!cfg.best_effort, "best_effort overridden");
    assert!(!cfg.prune_dead_writes, "prune_dead_writes overridden");
    assert_eq!(cfg.min_body_leaves, 4, "min_body_leaves overridden");

    plan.overrides
        .insert("refactor".to_owned(), json!({ "bogus": 1 }));
    assert!(
        RefactorConfig::from_plan(&plan).is_err(),
        "unknown key rejected"
    );
}

#[rstest]
#[case::non_table(json!(42))]
#[case::bad_roi_type(json!({ "roi_multiplier": "fast" }))]
#[case::non_positive_roi(json!({ "roi_multiplier": 0.0 }))]
#[case::bad_max_total(json!({ "max_total_params": -1 }))]
#[case::bad_best_effort(json!({ "best_effort": "yes" }))]
#[case::bad_prune_dead(json!({ "prune_dead_writes": 1 }))]
fn refactor_config_rejects_invalid_overrides(#[case] raw: Value) {
    let mut cfg = RefactorConfig::default();
    assert!(cfg.apply_json_override(&raw).is_err());
}
