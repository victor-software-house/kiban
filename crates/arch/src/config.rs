//! Config types for `kiban-arch`, containment, and `#L` checks.

mod parse;
#[cfg(test)]
mod tests;

use kiban_core::{
    error::KibanError,
    plan::{HealthConfig, HistoryConfig, Plan, Severity},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::parse::{
    apply_cargo_features, apply_diff_guard, apply_observed, as_obj, parse_bool,
    parse_containment_rules, parse_fan_overrides, parse_forbidden_list, parse_independence_list,
    parse_layers_list, parse_opt_usize, parse_pos_f64, parse_protected_list, parse_required_list,
    parse_severity, parse_str_list,
};
use crate::{drift::DriftConfig, reachability::ReachabilityConfig};

/// Allow and deny edge pairs checked on load.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleExamples {
    /// Edges (`source -> target`) that must pass.
    pub allow: Vec<(String, String)>,
    /// Edges (`source -> target`) that must fail.
    pub deny: Vec<(String, String)>,
}

/// Ordered layer stack supporting `|` siblings and `:` groups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerSpec {
    /// Rule name shown in output.
    pub name: String,
    /// Ordered layers from top down to base.
    pub layers: Vec<String>,
    /// Optional prefix such as `crates`.
    pub container: Option<String>,
    /// Waived edge globs (`source -> target`).
    pub ignore_imports: Vec<(String, String)>,
    /// Optional reason text.
    pub because: Option<String>,
    /// Edge examples checked on load.
    pub examples: RuleExamples,
    /// Rule severity.
    pub severity: Severity,
}

/// Direct or indirect blocked-import rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForbiddenRule {
    /// Rule name.
    pub name: String,
    /// Source globs.
    pub from: Vec<String>,
    /// Blocked target globs.
    pub to: Vec<String>,
    /// Allow indirect paths when `true`.
    pub allow_indirect_imports: bool,
    /// Waived edges (`source -> target`).
    pub ignore_imports: Vec<(String, String)>,
    /// Optional reason text.
    pub because: Option<String>,
    /// Edge examples checked on load.
    pub examples: RuleExamples,
    /// Rule severity.
    pub severity: Severity,
}

/// Mutual independence or `$1` slice isolation contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependenceRule {
    /// Rule name.
    pub name: String,
    /// Independent module globs (mutually forbidden).
    pub modules: Vec<String>,
    /// Optional regex with one capture group to split slices (`$1`).
    pub slice_pattern: Option<String>,
    /// Explicit import waivers (`source -> target`).
    pub ignore_imports: Vec<(String, String)>,
    /// Optional rationale note.
    pub because: Option<String>,
    /// Inline policy examples.
    pub examples: RuleExamples,
    /// Diagnostic severity.
    pub severity: Severity,
}

/// Facade encapsulation rule blocking direct imports into protected internals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedRule {
    /// Rule name.
    pub name: String,
    /// Protected module or directory prefix glob.
    pub root: String,
    /// Allowed public facade module globs.
    pub facade: Vec<String>,
    /// Explicit import waivers (`source -> target`).
    pub ignore_imports: Vec<(String, String)>,
    /// Optional rationale note.
    pub because: Option<String>,
    /// Inline policy examples.
    pub examples: RuleExamples,
    /// Diagnostic severity.
    pub severity: Severity,
}

/// Positive invariant asserting matching entry points import required targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredRule {
    /// Rule name.
    pub name: String,
    /// Matching entry-point module globs.
    pub from: Vec<String>,
    /// Target modules that every matching source must import.
    pub must_import: Vec<String>,
    /// Optional rationale note.
    pub because: Option<String>,
    /// Inline policy examples.
    pub examples: RuleExamples,
    /// Diagnostic severity.
    pub severity: Severity,
}

/// Per-glob fan-out cap override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCapOverride {
    /// Path or module glob.
    pub glob: String,
    /// Maximum allowed fan-out for matching modules.
    pub max_fan_out: usize,
}

/// Cargo `[features]` cycle and prod test-feature configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoFeatureConfig {
    /// Detect transitive Cargo `[features]` cycles.
    pub detect_cycles: bool,
    /// Glob patterns for test-only features forbidden in prod deps.
    pub test_feature_patterns: Vec<String>,
    /// Severity for feature errors.
    pub severity: Severity,
}

impl Default for CargoFeatureConfig {
    fn default() -> Self {
        Self {
            detect_cycles: true,
            test_feature_patterns: vec![
                "test-*".to_owned(),
                "testing".to_owned(),
                "test-utils".to_owned(),
            ],
            severity: Severity::Error,
        }
    }
}

/// Zero-config observed boundary crossing config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedConfig {
    /// Flag first-ever directory or crate crossings in diff mode.
    pub enabled: bool,
    /// Directory depth for observed crossings.
    pub depth: usize,
    /// Severity for new crossings.
    pub severity: Severity,
}

impl Default for ObservedConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            depth: 2,
            severity: Severity::Warn,
        }
    }
}

/// Diff anti-regression guard config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffGuardConfig {
    /// Enable diff regression checks on added lines.
    pub enabled: bool,
    /// Substrings matching inline disable directives.
    pub disable_patterns: Vec<String>,
    /// Substrings matching skipped tests.
    pub skipped_test_patterns: Vec<String>,
    /// Flag weaker `.kiban/init.luau` rule levels.
    pub guard_config_weakening: bool,
    /// Severity for diff regressions.
    pub severity: Severity,
}

impl Default for DiffGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            disable_patterns: vec![
                "kiban-disable".to_owned(),
                "eslint-disable".to_owned(),
                "@ts-ignore".to_owned(),
                "#[allow(".to_owned(),
            ],
            skipped_test_patterns: vec![
                "#[ignore]".to_owned(),
                "it.skip(".to_owned(),
                "test.skip(".to_owned(),
                "describe.skip(".to_owned(),
            ],
            guard_config_weakening: true,
            severity: Severity::Warn,
        }
    }
}

/// Plane B zero-import containment rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainmentRule {
    /// Rule name.
    pub name: String,
    /// Protected target (`path#symbol_glob` or file path).
    pub code: String,
    /// Globs where matching copies are forbidden.
    pub not_in: Vec<String>,
    /// Globs exempted from this rule.
    pub allow: Vec<String>,
    /// Active clone tiers (subset of `{1, 2, 3}`).
    pub tiers: Vec<u8>,
    /// Minimum similarity score for Tier 2/3 hits.
    pub min_similarity: f64,
    /// Optional rationale note.
    pub because: Option<String>,
    /// Per-rule idle severity override.
    pub on_idle: Option<Severity>,
    /// Violation severity.
    pub severity: Severity,
}

/// Plane B containment section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainmentConfig {
    /// Default severity when a rule matches zero targets or zero paths.
    pub on_idle: Severity,
    /// Declared containment rules.
    pub rules: Vec<ContainmentRule>,
}

impl Default for ContainmentConfig {
    fn default() -> Self {
        Self {
            on_idle: Severity::Warn,
            rules: Vec::new(),
        }
    }
}

/// Markdown relative `#L` line-anchor check configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineAnchorConfig {
    /// Enable relative `#L` link checks.
    pub enabled: bool,
    /// Markdown file globs to inspect.
    pub globs: Vec<String>,
    /// Globs to skip.
    pub ignore: Vec<String>,
    /// Severity for broken links.
    pub severity: Severity,
}

impl Default for LineAnchorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            globs: vec!["**/*.md".to_owned()],
            ignore: vec!["**/node_modules/**".to_owned(), "**/target/**".to_owned()],
            severity: Severity::Error,
        }
    }
}

/// Full configuration for `kiban-arch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "declarative architecture switches parsed from .kiban/init.luau"
)]
pub struct ArchConfig {
    /// Ordered layer contracts.
    pub layers: Vec<LayerSpec>,
    /// Forbidden import contracts.
    pub forbidden: Vec<ForbiddenRule>,
    /// Independence and `$1` slice rules.
    pub independence: Vec<IndependenceRule>,
    /// Protected facade rules.
    pub protected: Vec<ProtectedRule>,
    /// Required import rules.
    pub required: Vec<RequiredRule>,
    /// Severity for stale `ignore_imports` waivers.
    pub on_stale_waiver: Severity,
    /// Enable module-graph cycle checks.
    pub detect_cycles: bool,
    /// Require sibling modules inside the same directory to be acyclic.
    pub acyclic_siblings: bool,
    /// Weight multiplier for upward-layer edges in cycle-breaker cuts.
    pub layer_breaker_weight: f64,
    /// Cycle finding severity.
    pub cycle_severity: Severity,
    /// Optional global max fan-in cap.
    pub max_fan_in: Option<usize>,
    /// Optional global max fan-out cap.
    pub max_fan_out: Option<usize>,
    /// Per-glob fan-out cap overrides.
    pub max_fan_out_overrides: Vec<FanCapOverride>,
    /// Enforce Stable Dependencies Principle (`I(src) >= I(dst)`).
    pub enforce_sdp: bool,
    /// Flag disjoint internal package components.
    pub flag_disjoint_packages: bool,
    /// Cargo `[features]` cycle and test-feature config.
    pub cargo_features: CargoFeatureConfig,
    /// Zero-config observed boundary crossing config.
    pub observed: ObservedConfig,
    /// Diff anti-regression guard config.
    pub diff_guard: DiffGuardConfig,
    /// Fail non-zero when any active check has degraded evidence.
    pub require_evidence: bool,
    /// Plane B zero-import containment rules.
    pub containment: ContainmentConfig,
    /// Markdown `#L` anchor check config.
    pub line_anchor: LineAnchorConfig,
    /// Outlier call-site and Plane C intent-drift config.
    pub drift: DriftConfig,
    /// Dual-root dead-code reachability and confidence config.
    pub reachability: ReachabilityConfig,
    /// Health score settings.
    pub health: HealthConfig,
    /// Git co-change, migration guard, and shallow-history settings.
    pub history: HistoryConfig,
    /// Ordered repository `ignore` globs forwarded to git history mining.
    pub repo_ignore_patterns: Vec<String>,
}

impl Default for ArchConfig {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            forbidden: Vec::new(),
            independence: Vec::new(),
            protected: Vec::new(),
            required: Vec::new(),
            on_stale_waiver: Severity::Error,
            detect_cycles: true,
            acyclic_siblings: false,
            layer_breaker_weight: 2.0,
            cycle_severity: Severity::Error,
            max_fan_in: None,
            max_fan_out: None,
            max_fan_out_overrides: Vec::new(),
            enforce_sdp: false,
            flag_disjoint_packages: false,
            cargo_features: CargoFeatureConfig::default(),
            observed: ObservedConfig::default(),
            diff_guard: DiffGuardConfig::default(),
            require_evidence: false,
            containment: ContainmentConfig::default(),
            line_anchor: LineAnchorConfig::default(),
            drift: DriftConfig::default(),
            reachability: ReachabilityConfig::default(),
            health: HealthConfig::default(),
            history: HistoryConfig::default(),
            repo_ignore_patterns: Vec::new(),
        }
    }
}

impl ArchConfig {
    /// Loads `ArchConfig` from `plan.overrides` (`architecture`, `containment`,
    /// `docs/line-anchor`, `intent_drift`, `reachability`, `health`, and
    /// `history`).
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Plan`] on unknown keys or bad field types.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let heuristic_severity = if plan.is_strict() { Severity::Error } else { Severity::Warn };
        let mut cfg = Self {
            require_evidence: plan.is_strict(),
            drift: DriftConfig {
                severity: heuristic_severity,
                ..DriftConfig::default()
            },
            reachability: ReachabilityConfig {
                severity: heuristic_severity,
                ..ReachabilityConfig::default()
            },
            repo_ignore_patterns: plan
                .ignore
                .entries
                .iter()
                .flat_map(|entry| entry.paths.iter().cloned())
                .collect(),
            ..Self::default()
        };
        if let Some(raw) = plan.overrides.get("architecture") {
            cfg.apply_architecture_json(raw)?;
        }
        if let Some(raw) = plan.overrides.get("containment") {
            cfg.apply_containment_json(raw)?;
        }
        if let Some(raw) = plan.overrides.get("docs/line-anchor") {
            cfg.apply_line_anchor_json(raw)?;
        }
        if let Some(raw) = plan.overrides.get("intent_drift") {
            cfg.drift = cfg.drift.apply_json_override(raw)?;
        }
        if let Some(raw) = plan.overrides.get("reachability") {
            cfg.reachability = cfg.reachability.apply_json_override(raw)?;
        }
        cfg.health = HealthConfig::from_plan(plan)?;
        cfg.history = HistoryConfig::from_plan(plan)?;
        Ok(cfg)
    }

    fn apply_architecture_json(&mut self, raw: &Value) -> Result<(), KibanError> {
        let obj = as_obj(raw, "architecture")?;
        for (key, val) in obj {
            match key.as_str() {
                "layers" => self.layers = parse_layers_list(val)?,
                "forbidden" => self.forbidden = parse_forbidden_list(val)?,
                "independence" => self.independence = parse_independence_list(val)?,
                "protected" => self.protected = parse_protected_list(val)?,
                "required" => self.required = parse_required_list(val)?,
                "on_stale_waiver" => self.on_stale_waiver = parse_severity(val, key)?,
                "detect_cycles" => self.detect_cycles = parse_bool(val, key)?,
                "acyclic_siblings" => self.acyclic_siblings = parse_bool(val, key)?,
                "layer_breaker_weight" => {
                    self.layer_breaker_weight = parse_pos_f64(val, "architecture", key)?;
                }
                "cycle_severity" => self.cycle_severity = parse_severity(val, key)?,
                "max_fan_in" => self.max_fan_in = parse_opt_usize(val, key)?,
                "max_fan_out" => self.max_fan_out = parse_opt_usize(val, key)?,
                "max_fan_out_overrides" => self.max_fan_out_overrides = parse_fan_overrides(val)?,
                "enforce_sdp" => self.enforce_sdp = parse_bool(val, key)?,
                "flag_disjoint_packages" => self.flag_disjoint_packages = parse_bool(val, key)?,
                "cargo_features" => apply_cargo_features(&mut self.cargo_features, val)?,
                "observed" => apply_observed(&mut self.observed, val)?,
                "diff_guard" => apply_diff_guard(&mut self.diff_guard, val)?,
                "require_evidence" => self.require_evidence = parse_bool(val, key)?,
                "containment" => self.apply_containment_json(val)?,
                "line_anchor" => self.apply_line_anchor_json(val)?,
                other => {
                    return Err(KibanError::unknown_option("architecture", other));
                }
            }
        }
        Ok(())
    }

    fn apply_containment_json(&mut self, raw: &Value) -> Result<(), KibanError> {
        let obj = as_obj(raw, "containment")?;
        for (key, val) in obj {
            match key.as_str() {
                "on_idle" => self.containment.on_idle = parse_severity(val, key)?,
                "rules" => self.containment.rules = parse_containment_rules(val)?,
                other => {
                    return Err(KibanError::unknown_option("containment", other));
                }
            }
        }
        Ok(())
    }

    fn apply_line_anchor_json(&mut self, raw: &Value) -> Result<(), KibanError> {
        let obj = as_obj(raw, "docs/line-anchor")?;
        for (key, val) in obj {
            match key.as_str() {
                "enabled" => self.line_anchor.enabled = parse_bool(val, key)?,
                "globs" => self.line_anchor.globs = parse_str_list(val, key)?,
                "ignore" => self.line_anchor.ignore = parse_str_list(val, key)?,
                "severity" => self.line_anchor.severity = parse_severity(val, key)?,
                other => {
                    return Err(KibanError::unknown_option("docs/line-anchor", other));
                }
            }
        }
        Ok(())
    }
}
