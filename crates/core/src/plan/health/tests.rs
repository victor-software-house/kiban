use rstest::rstest;
use serde_json::json;

use super::{HealthConfig, PillarEvidence, compute_health_score};
use crate::plan::Plan;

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
