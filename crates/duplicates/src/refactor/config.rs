//! Settings for clone extraction and gain gates.

#[cfg(test)]
mod tests;

use kiban_core::{
    error::KibanError,
    plan::{ExtractToFileConfig, Plan},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default gain ratio required to propose a helper.
pub const DEFAULT_ROI_MULTIPLIER: f64 = 1.75;
/// Default max total parameters on a shared helper.
pub const DEFAULT_MAX_TOTAL_PARAMS: usize = 5;
/// Default max differing parameters bound across sites.
pub const DEFAULT_MAX_DIVERGENCE_PARAMS: usize = 3;
/// Default min leaf tokens in a shared body.
pub const DEFAULT_MIN_BODY_LEAVES: usize = 6;

/// Tunable limits for cross-file clone extraction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefactorConfig {
    /// Required ratio (`roi_multiplier * call_leaves < body_leaves`).
    pub roi_multiplier: f64,
    /// Maximum total parameters allowed on the shared function.
    pub max_total_params: usize,
    /// Maximum differing subexpressions bound as parameters.
    pub max_divergence_params: usize,
    /// Recover cleanly when one site has minor mid-edit syntax errors.
    pub best_effort: bool,
    /// Omit output variables overwritten on all paths after the block.
    pub prune_dead_writes: bool,
    /// Minimum AST leaf count inside an extractable body.
    pub min_body_leaves: usize,
    /// Cross-file item extraction settings (`refactor.extract_to_file`).
    #[serde(default)]
    pub extract_to_file: ExtractToFileConfig,
}

impl Default for RefactorConfig {
    fn default() -> Self {
        Self {
            roi_multiplier: DEFAULT_ROI_MULTIPLIER,
            max_total_params: DEFAULT_MAX_TOTAL_PARAMS,
            max_divergence_params: DEFAULT_MAX_DIVERGENCE_PARAMS,
            best_effort: true,
            prune_dead_writes: true,
            min_body_leaves: DEFAULT_MIN_BODY_LEAVES,
            extract_to_file: ExtractToFileConfig::default(),
        }
    }
}

impl RefactorConfig {
    /// Reads overrides from `configure "refactor" { ... }` in `plan`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on unknown keys or out-of-range values.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        if let Some(raw) = plan.overrides.get("refactor") {
            cfg.apply_json_override(raw)?;
        }
        Ok(cfg)
    }

    /// Applies one JSON table from `.kiban/init.luau`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] on unknown keys or bad types.
    pub fn apply_json_override(&mut self, raw: &Value) -> Result<(), KibanError> {
        let obj = raw
            .as_object()
            .ok_or_else(|| KibanError::invalid_option("refactor", "config", "must be a table"))?;
        for (key, val) in obj {
            match key.as_str() {
                "roi_multiplier" => {
                    let mult = val.as_f64().ok_or_else(|| {
                        KibanError::invalid_option("refactor", "roi_multiplier", "must be a number")
                    })?;
                    if !mult.is_finite() || mult <= 0.0 {
                        return Err(KibanError::out_of_range(
                            "refactor.roi_multiplier",
                            mult,
                            "must be finite and > 0",
                        ));
                    }
                    self.roi_multiplier = mult;
                }
                "max_total_params" => self.max_total_params = parse_usize(val, key)?,
                "max_divergence_params" => self.max_divergence_params = parse_usize(val, key)?,
                "min_body_leaves" => self.min_body_leaves = parse_usize(val, key)?,
                "best_effort" => {
                    self.best_effort = val.as_bool().ok_or_else(|| {
                        KibanError::invalid_option("refactor", "best_effort", "must be a boolean")
                    })?;
                }
                "prune_dead_writes" => {
                    self.prune_dead_writes = val.as_bool().ok_or_else(|| {
                        KibanError::invalid_option(
                            "refactor",
                            "prune_dead_writes",
                            "must be a boolean",
                        )
                    })?;
                }
                "extract_to_file" => {
                    self.extract_to_file.apply_json_override(val)?;
                }
                other => {
                    return Err(KibanError::unknown_option("refactor", other));
                }
            }
        }
        Ok(())
    }
}

fn parse_usize(raw: &Value, key: &str) -> Result<usize, KibanError> {
    let n = raw.as_u64().ok_or_else(|| {
        KibanError::invalid_option("refactor", key, "must be a non-negative integer")
    })?;
    usize::try_from(n)
        .map_err(|err| KibanError::out_of_range(format!("refactor.{key}"), n, err.to_string()))
}
