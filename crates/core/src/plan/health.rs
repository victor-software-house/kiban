//! Bayesian shrinkage health score across validation pillars.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use crate::{error::KibanError, plan::Plan};

/// Default Bayesian prior line count preventing tiny-repo score swings.
pub const DEFAULT_PRIOR_LINES: f64 = 2_000.0;
/// Default Bayesian prior finding rate per line (0.5 findings per 100 lines).
pub const DEFAULT_PRIOR_RATE: f64 = 0.005;
/// Default finding density where a pillar score decays to 50.0.
pub const DEFAULT_HALF_LIFE_DENSITY: f64 = 0.02;

/// Configurable parameters for the Bayesian shrinkage health score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HealthConfig {
    /// Bayesian prior strength in source lines (default `2000.0`).
    pub prior_lines: f64,
    /// Prior expected findings per source line (default `0.005`).
    pub prior_rate: f64,
    /// Shrunk finding density mapping to a `50.0` score (default `0.02`).
    pub half_life_density: f64,
    /// Per-pillar weights used in the coverage-weighted geometric mean.
    #[serde(
        default = "default_pillar_weights",
        deserialize_with = "deserialize_pillar_weights"
    )]
    pub pillar_weights: BTreeMap<String, f64>,
}

fn default_pillar_weights() -> BTreeMap<String, f64> {
    BTreeMap::from([
        ("lint".to_owned(), 1.0),
        ("clones".to_owned(), 1.0),
        ("arch".to_owned(), 1.0),
        ("drift".to_owned(), 0.8),
        ("reachability".to_owned(), 0.8),
    ])
}

fn deserialize_pillar_weights<'de, D>(deserializer: D) -> Result<BTreeMap<String, f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let mut weights = default_pillar_weights();
    weights.extend(BTreeMap::<String, f64>::deserialize(deserializer)?);
    Ok(weights)
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self {
            prior_lines: DEFAULT_PRIOR_LINES,
            prior_rate: DEFAULT_PRIOR_RATE,
            half_life_density: DEFAULT_HALF_LIFE_DENSITY,
            pillar_weights: default_pillar_weights(),
        }
    }
}

impl HealthConfig {
    /// Loads health overrides from `configure "health" { ... }` in `plan`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when an override is invalid or out of range.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let Some(val) = plan.overrides.get("health") else {
            return Ok(Self::default());
        };
        if !val.is_object() {
            return Err(KibanError::invalid_option(
                "health",
                "override",
                "must be a table",
            ));
        }
        let cfg: Self = serde_json::from_value(val.clone())
            .map_err(|err| KibanError::parse("health override", err))?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        for (field, actual, valid, constraint) in [
            (
                "health.prior_lines",
                self.prior_lines,
                self.prior_lines.is_finite() && self.prior_lines >= 0.0,
                "must be a number >= 0.0",
            ),
            (
                "health.prior_rate",
                self.prior_rate,
                self.prior_rate.is_finite() && self.prior_rate >= 0.0,
                "must be a number >= 0.0",
            ),
            (
                "health.half_life_density",
                self.half_life_density,
                self.half_life_density.is_finite() && self.half_life_density > 0.0,
                "must be > 0.0",
            ),
        ] {
            if !valid {
                return Err(KibanError::out_of_range(field, actual, constraint));
            }
        }
        for (name, weight) in &self.pillar_weights {
            if !weight.is_finite() || *weight < 0.0 {
                return Err(KibanError::invalid_option(
                    "health.pillar_weights",
                    name.as_str(),
                    "must be a number >= 0.0",
                ));
            }
        }
        Ok(())
    }
}

/// Raw evidence collected for one validation pillar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PillarEvidence {
    /// Pillar name (`lint`, `clones`, `arch`, `drift`, `reachability`).
    pub name: String,
    /// Finding count emitted by this pillar.
    pub findings: usize,
    /// Total source lines scanned by this pillar.
    pub analyzed_lines: usize,
    /// Evidence coverage ratio in `[0.0, 1.0]`.
    pub coverage_ratio: f64,
}

/// Computed score details for one pillar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PillarScore {
    /// Pillar name.
    pub name: String,
    /// Raw findings per analyzed line.
    pub raw_density: f64,
    /// Bayesian-shrunk findings per line.
    pub shrunk_density: f64,
    /// Pillar score in `[0.0, 100.0]`.
    pub score: f64,
    /// Effective coverage ratio in `[0.0, 1.0]`.
    pub coverage_ratio: f64,
    /// Configured pillar weight.
    pub weight: f64,
}

/// Repository health summary across active pillars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthReport {
    /// Coverage-weighted geometric mean score in `[0.0, 100.0]`.
    pub overall_score: f64,
    /// Prior lines used for Bayesian shrinkage.
    pub prior_lines: f64,
    /// Per-pillar score breakdown.
    pub pillars: Vec<PillarScore>,
}

/// Computes a smooth, coverage-weighted Bayesian shrinkage health score across
/// `pillars`.
#[must_use]
pub fn compute_health_score(pillars: &[PillarEvidence], config: &HealthConfig) -> HealthReport {
    let mut scored = Vec::with_capacity(pillars.len());
    let mut weighted_log_sum = 0.0f64;
    let mut weight_total = 0.0f64;

    for ev in pillars {
        let lines = usize_to_f64(ev.analyzed_lines);
        let findings = usize_to_f64(ev.findings);
        let raw_density = if lines > 0.0 { findings / lines } else { 0.0 };
        let denom = lines + config.prior_lines;
        let shrunk_density = if denom > 0.0 {
            config.prior_rate.mul_add(config.prior_lines, findings) / denom
        } else {
            0.0
        };
        let half_life = config.half_life_density.max(1e-9);
        let score = (100.0 * 0.5_f64.powf(shrunk_density / half_life)).clamp(0.0, 100.0);
        let coverage = ev.coverage_ratio.clamp(0.0, 1.0);
        let weight = config
            .pillar_weights
            .get(&ev.name)
            .copied()
            .unwrap_or(1.0)
            .max(0.0);
        let eff_weight = weight * coverage;
        if eff_weight > 0.0 {
            weighted_log_sum = eff_weight.mul_add(score.max(1e-6).ln(), weighted_log_sum);
            weight_total += eff_weight;
        }
        scored.push(PillarScore {
            name: ev.name.clone(),
            raw_density: round4(raw_density),
            shrunk_density: round4(shrunk_density),
            score: round2(score),
            coverage_ratio: round4(coverage),
            weight,
        });
    }

    let overall = if weight_total > 0.0 {
        (weighted_log_sum / weight_total).exp().clamp(0.0, 100.0)
    } else {
        100.0
    };

    HealthReport {
        overall_score: round2(overall),
        prior_lines: config.prior_lines,
        pillars: scored,
    }
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}
