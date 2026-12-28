use rstest::rstest;
use serde_json::json;

use super::{
    AutoImportConfig, AutoImportRankWeights, DEFAULT_MIN_SORT_CONFIDENCE, ImportComparator,
    ImportGroupRule, ImportGroupStrategy, ImportSortMode, ImportsConfig, ImportsOverride,
    OrganizeImportsConfig, OrganizeImportsOverride,
};
use crate::{error::KibanError, plan::Plan};

#[test]
fn defaults_match_spec_contract() {
    let cfg = ImportsConfig::default();
    assert!(!cfg.organize.enabled, "disabled until opted in");
    assert_eq!(
        cfg.organize.group_strategy,
        ImportGroupStrategy::PreserveBlankLines
    );
    assert_eq!(cfg.organize.groups, ImportGroupRule::default_groups());
    assert_eq!(cfg.organize.sort_mode, ImportSortMode::Auto);
    assert_eq!(
        cfg.organize.default_sort_mode,
        ImportComparator::LexInsensitive
    );
    assert_eq!(
        cfg.organize.min_sort_confidence.to_bits(),
        DEFAULT_MIN_SORT_CONFIDENCE.to_bits()
    );
    assert!(cfg.organize.side_effect_boundary);
    assert!(cfg.organize.merge_duplicates);
    assert!(!cfg.organize.remove_unused);
    assert!(cfg.auto_import.prefer_direct_over_barrel);
    assert!(cfg.auto_import.avoid_scc_cycles);
    assert_eq!(
        cfg.auto_import.rank_weights,
        AutoImportRankWeights::default()
    );
    cfg.validate().expect("default imports config validates");
}

#[rstest]
#[case::preserve_snake("preserve_blank_lines", ImportGroupStrategy::PreserveBlankLines)]
#[case::preserve_kebab("preserve-blank-lines", ImportGroupStrategy::PreserveBlankLines)]
#[case::rules("rules", ImportGroupStrategy::Rules)]
fn import_group_strategy_parses_literals(#[case] raw: &str, #[case] expected: ImportGroupStrategy) {
    assert_eq!(
        ImportGroupStrategy::parse(raw).expect("valid group strategy"),
        expected
    );
}

#[rstest]
#[case::auto("auto", ImportSortMode::Auto)]
#[case::lex_sensitive("lex_sensitive", ImportSortMode::LexSensitive)]
#[case::lex_insensitive("lex-insensitive", ImportSortMode::LexInsensitive)]
#[case::natural("natural", ImportSortMode::Natural)]
#[case::path_depth("path_depth", ImportSortMode::PathDepth)]
#[case::none("none", ImportSortMode::None)]
fn import_sort_mode_parses_literals(#[case] raw: &str, #[case] expected: ImportSortMode) {
    assert_eq!(
        ImportSortMode::parse(raw).expect("valid sort mode"),
        expected
    );
}

#[rstest]
#[case::below_floor(0.49)]
#[case::above_ceil(1.01)]
#[case::nan(f64::NAN)]
fn organize_config_rejects_out_of_range_confidence(#[case] value: f64) {
    let cfg = OrganizeImportsConfig {
        min_sort_confidence: value,
        ..OrganizeImportsConfig::default()
    };
    let err = cfg
        .validate()
        .expect_err("out-of-range confidence must fail");
    assert!(matches!(
        err,
        KibanError::OutOfRange {
            name: _,
            actual: _,
            constraint: _
        }
    ));
}

#[test]
fn auto_import_rejects_negative_weight() {
    let cfg = AutoImportConfig {
        rank_weights: AutoImportRankWeights {
            cycle_penalty: -1.0,
            ..AutoImportRankWeights::default()
        },
        ..AutoImportConfig::default()
    };
    let err = cfg.validate().expect_err("negative weight must fail");
    assert!(matches!(
        err,
        KibanError::OutOfRange {
            name: _,
            actual: _,
            constraint: _
        }
    ));
}

#[test]
fn plan_resolves_imports_from_configure_and_direct_override() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "imports".to_owned(),
        json!({
            "organize": {
                "enabled": true,
                "group_strategy": "rules",
                "sort_mode": "natural",
                "min_sort_confidence": 0.85,
                "remove_unused": true,
            },
            "auto_import": {
                "prefer_direct_over_barrel": false,
                "rank_weights": {
                    "direct_over_barrel": 250.0,
                },
                "preferred_paths": ["@app/**"],
            },
        }),
    );
    let direct = ImportsOverride::from_flat_organize_json(&json!({
        "sort_mode": "path_depth",
        "auto_import": {
            "avoid_scc_cycles": false,
        }
    }))
    .expect("parse flat organize json");
    plan.imports = Some(direct);

    let resolved = plan.resolve_imports_config().expect("resolve imports");
    assert!(resolved.organize.enabled);
    assert_eq!(resolved.organize.group_strategy, ImportGroupStrategy::Rules);
    assert_eq!(resolved.organize.sort_mode, ImportSortMode::PathDepth);
    assert_eq!(
        resolved.organize.min_sort_confidence.to_bits(),
        0.85_f64.to_bits()
    );
    assert!(resolved.organize.remove_unused);
    assert!(!resolved.auto_import.prefer_direct_over_barrel);
    assert!(!resolved.auto_import.avoid_scc_cycles);
    assert_eq!(
        resolved
            .auto_import
            .rank_weights
            .direct_over_barrel
            .to_bits(),
        250.0_f64.to_bits()
    );
    assert_eq!(resolved.auto_import.preferred_paths, vec!["@app/**"]);
}

#[test]
fn cli_override_layers_above_config() {
    let base = OrganizeImportsConfig {
        enabled: false,
        group_strategy: ImportGroupStrategy::PreserveBlankLines,
        sort_mode: ImportSortMode::Auto,
        ..OrganizeImportsConfig::default()
    };
    let updated = base.with_overlay(OrganizeImportsOverride {
        enabled: Some(true),
        group_strategy: Some(ImportGroupStrategy::Rules),
        sort_mode: Some(ImportSortMode::Natural),
        ..OrganizeImportsOverride::default()
    });
    assert!(updated.enabled);
    assert_eq!(updated.group_strategy, ImportGroupStrategy::Rules);
    assert_eq!(updated.sort_mode, ImportSortMode::Natural);
}
