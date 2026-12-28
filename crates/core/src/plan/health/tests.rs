use rstest::rstest;
use serde_json::{Value as JsonValue, json};

use super::{HealthConfig, PillarEvidence, compute_health_score};
use crate::{error::KibanError, plan::Plan};

#[test]
fn bayesian_prior_steadies_small_repo_health_score() {
    let cfg = HealthConfig::default();
    let clean_small = compute_health_score(
        &[PillarEvidence {
            name: "lint".to_owned(),
            findings: 0,
            analyzed_lines: 100,
            coverage_ratio: 1.0,
        }],
        &cfg,
    );
    let one_warn_small = compute_health_score(
        &[PillarEvidence {
            name: "lint".to_owned(),
            findings: 1,
            analyzed_lines: 100,
            coverage_ratio: 1.0,
        }],
        &cfg,
    );

    // Without Bayesian shrinkage, 1 warning in 100 lines (0.01 density) would
    // swing the score by ~30 points. With PRIOR_LINES = 2000, the drop stays
    // gentle.
    let drop = clean_small.overall_score - one_warn_small.overall_score;
    assert!(
        drop > 0.0 && drop < 5.0,
        "small repo drop should stay smooth (< 5 pts), got {drop:.2}"
    );
    assert!(
        one_warn_small.overall_score > 75.0,
        "one warning in 100 lines stays healthy: {}",
        one_warn_small.overall_score
    );
}

#[rstest]
#[case::clean_large(0, 10_000, 90.0, 100.0)]
#[case::moderate_density(100, 10_000, 50.0, 80.0)]
#[case::high_density(500, 10_000, 5.0, 35.0)]
fn score_decays_monotonically_with_density(
    #[case] findings: usize,
    #[case] lines: usize,
    #[case] min_score: f64,
    #[case] max_score: f64,
) {
    let report = compute_health_score(
        &[PillarEvidence {
            name: "arch".to_owned(),
            findings,
            analyzed_lines: lines,
            coverage_ratio: 1.0,
        }],
        &HealthConfig::default(),
    );
    assert!(
        report.overall_score >= min_score && report.overall_score <= max_score,
        "expected score in [{min_score}, {max_score}], got {}",
        report.overall_score
    );
}

#[test]
fn coverage_weighted_geometric_mean_respects_overrides() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "health".to_owned(),
        json!({
            "prior_lines": 500,
            "pillar_weights": { "lint": 2.0, "drift": 0.5 }
        }),
    );
    let cfg = HealthConfig::from_plan(&plan).expect("parse health config");
    let report = compute_health_score(
        &[
            PillarEvidence {
                name: "lint".to_owned(),
                findings: 2,
                analyzed_lines: 2_000,
                coverage_ratio: 1.0,
            },
            PillarEvidence {
                name: "drift".to_owned(),
                findings: 20,
                analyzed_lines: 2_000,
                coverage_ratio: 0.25,
            },
        ],
        &cfg,
    );
    let rendered = serde_json::to_string_pretty(&report).expect("serialize health report");
    insta::assert_snapshot!("health_score_report", rendered);
}

#[test]
fn compute_health_score_handles_zero_lines_and_zero_weight() {
    let cfg = HealthConfig {
        prior_lines: 0.0,
        ..HealthConfig::default()
    };
    let report = compute_health_score(
        &[PillarEvidence {
            name: "lint".to_owned(),
            findings: 0,
            analyzed_lines: 0,
            coverage_ratio: 0.0,
        }],
        &cfg,
    );
    assert_eq!(
        report.overall_score.to_bits(),
        100.0_f64.to_bits(),
        "zero effective weight defaults to 100.0"
    );
    assert_eq!(
        report.pillars[0].shrunk_density.to_bits(),
        0.0_f64.to_bits(),
        "zero denominator yields zero shrunk_density"
    );
}

#[rstest]
#[case::non_object(r#""bad""#, "health", "override", "must be a table")]
#[case::negative_pillar_weight(
    r#"{"pillar_weights": {"lint": -0.5}}"#,
    "health.pillar_weights",
    "lint",
    "must be a number >= 0.0"
)]
fn from_plan_rejects_invalid_health_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
    #[case] expected_reason: &str,
) {
    let mut plan = Plan::default();
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    plan.overrides.insert("health".to_owned(), val);
    let err = HealthConfig::from_plan(&plan).expect_err("invalid health override must fail");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "section");
    assert_eq!(key, expected_key, "key");
    assert_eq!(reason, expected_reason, "reason");
}

#[rstest]
#[case::negative_prior_lines(
    r#"{"prior_lines": -1.0}"#,
    "health.prior_lines",
    "-1",
    "must be a number >= 0.0"
)]
#[case::negative_prior_rate(
    r#"{"prior_rate": -0.01}"#,
    "health.prior_rate",
    "-0.01",
    "must be a number >= 0.0"
)]
#[case::zero_half_life(
    r#"{"half_life_density": 0.0}"#,
    "health.half_life_density",
    "0",
    "must be > 0.0"
)]
fn from_plan_rejects_out_of_range_health_bounds(
    #[case] input: &str,
    #[case] expected_name: &str,
    #[case] expected_actual: &str,
    #[case] expected_constraint: &str,
) {
    let mut plan = Plan::default();
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    plan.overrides.insert("health".to_owned(), val);
    let err = HealthConfig::from_plan(&plan).expect_err("out of range health value must fail");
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

#[test]
fn from_plan_rejects_unknown_health_field() {
    let mut plan = Plan::default();
    plan.overrides
        .insert("health".to_owned(), json!({"unknown": 1}));
    let err = HealthConfig::from_plan(&plan).expect_err("unknown health field must fail");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse error, got {err:?}");
    };
    assert_eq!(format, "health override", "parse format label");
    assert!(!detail.is_empty(), "parse detail non-empty");
}
