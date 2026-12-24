//! Immutable Phase 1 execution plan types and profile filtering.

mod baseline;
mod edit_plan;
mod health;
mod overlay;
mod policy;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use self::baseline::{
    BaselineMatchTier, BaselineRow, DEFAULT_CONTEXT_WEIGHT, DEFAULT_DICE_LCS_FLOOR,
    DEFAULT_LINE_WEIGHT, ShapeTraits, StructuralBaseline, TiebreakConfig, weighted_dice_lcs,
};
pub use self::edit_plan::{
    ByteEdit, DEFAULT_FIX_MIN_CONFIDENCE, EditApplyOutcome, EditPlan, FileEditPlan,
};
pub use self::health::{
    DEFAULT_HALF_LIFE_DENSITY, DEFAULT_PRIOR_LINES, DEFAULT_PRIOR_RATE, HealthConfig, HealthReport,
    PillarEvidence, PillarScore, compute_health_score,
};
pub use self::overlay::{MergeField, MergedMap};
pub use self::policy::{
    AuditLevel, DEFAULT_DISABLE_PREFIX, DEFAULT_LSP_DEBOUNCE_MS,
    DEFAULT_SANITY_MAX_PER_RULE_PER_FILE, DEFAULT_SANITY_MAX_TOTAL_PER_FILE,
    DEFAULT_SUPPRESSIONS_PATH, DisableConfig, IgnoreConfig, IgnoreEntry, LspPolicyConfig,
    SanityConfig, SuppressionsConfig,
};
use crate::error::KibanError;

/// Diagnostic severity for a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Fails `kiban check`.
    Error,
    /// Reported without failing `kiban check`.
    Warn,
    /// Disabled rule.
    Off,
}

impl Severity {
    /// Accepted Luau string literals for `Severity`.
    pub const LUAU_LITERALS: &[&str] = &["error", "warn", "warning", "off"];

    /// Parses a Luau severity string (`error`, `warn`, `warning`, or `off`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when the string is not a recognized
    /// severity.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "off" => Ok(Self::Off),
            other => Err(KibanError::Plan(format!(
                r#"unknown severity {other:?}; expected "error", "warn", or "off""#
            ))),
        }
    }
}

/// Operating system filter on a check or profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetOs {
    /// macOS (`darwin`).
    Macos,
    /// Linux.
    Linux,
}

impl TargetOs {
    /// Accepted Luau string literals for `TargetOs`.
    pub const LUAU_LITERALS: &[&str] = &["macos", "linux"];

    /// Parses a Luau OS filter (`macos` or `linux`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] for unsupported OS names.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "macos" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(KibanError::Plan(format!(
                r#"unknown os {other:?}; expected "macos" or "linux""#
            ))),
        }
    }
}

/// Default compressed release binary cap (`3_500_000` bytes at gzip level 9).
pub const DEFAULT_COMPRESSED_MAX_BYTES: u64 = 3_500_000;
/// Default unpacked stripped release binary cap (`9_000_000` bytes).
pub const DEFAULT_UNPACKED_MAX_BYTES: u64 = 9_000_000;
/// Default gzip compression level (`9`).
pub const DEFAULT_COMPRESSION_LEVEL: u8 = 9;
/// Default headroom warning ratio (`0.95` of either cap).
pub const DEFAULT_SIZE_WARN_RATIO: f64 = 0.95;

/// Configurable release binary-size budget declared via `size_budget { ... }`
/// or `configure "size-budget" { ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SizeBudgetConfig {
    /// Maximum allowed compressed binary size in bytes.
    pub compressed_max_bytes: u64,
    /// Maximum allowed unpacked stripped binary size in bytes.
    pub unpacked_max_bytes: u64,
    /// Gzip compression level (`1` through `9`).
    pub compression_level: u8,
    /// Ratio (`0.0 < warn_ratio <= 1.0`) above which a headroom warning fires.
    pub warn_ratio: f64,
}

impl Default for SizeBudgetConfig {
    fn default() -> Self {
        Self {
            compressed_max_bytes: DEFAULT_COMPRESSED_MAX_BYTES,
            unpacked_max_bytes: DEFAULT_UNPACKED_MAX_BYTES,
            compression_level: DEFAULT_COMPRESSION_LEVEL,
            warn_ratio: DEFAULT_SIZE_WARN_RATIO,
        }
    }
}

/// Partial size-budget overrides declared in `.kiban/init.luau`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeBudgetOverride {
    /// Optional override for compressed binary cap in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_max_bytes: Option<u64>,
    /// Optional override for unpacked binary cap in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpacked_max_bytes: Option<u64>,
    /// Optional override for gzip compression level (`1..=9`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression_level: Option<u8>,
    /// Optional override for headroom warning ratio (`0.0 < ratio <= 1.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_ratio: Option<f64>,
}

impl SizeBudgetOverride {
    /// Merges non-empty fields from `other` onto `self`.
    pub const fn merge_from(&mut self, other: &Self) {
        if let Some(val) = other.compressed_max_bytes {
            self.compressed_max_bytes = Some(val);
        }
        if let Some(val) = other.unpacked_max_bytes {
            self.unpacked_max_bytes = Some(val);
        }
        if let Some(val) = other.compression_level {
            self.compression_level = Some(val);
        }
        if let Some(val) = other.warn_ratio {
            self.warn_ratio = Some(val);
        }
    }

    /// Resolves a complete [`SizeBudgetConfig`] by layering `self` over
    /// defaults.
    #[must_use]
    pub fn resolve(&self) -> SizeBudgetConfig {
        let defaults = SizeBudgetConfig::default();
        SizeBudgetConfig {
            compressed_max_bytes: self
                .compressed_max_bytes
                .unwrap_or(defaults.compressed_max_bytes),
            unpacked_max_bytes: self
                .unpacked_max_bytes
                .unwrap_or(defaults.unpacked_max_bytes),
            compression_level: self.compression_level.unwrap_or(defaults.compression_level),
            warn_ratio: self.warn_ratio.unwrap_or(defaults.warn_ratio),
        }
    }
}

/// Top-level repository settings declared via `repo { ... }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepoSettings {
    /// Default Git branch name (`main` when omitted).
    pub default_branch: Option<String>,
    /// Generated file globs skipped by linters.
    pub generated: Vec<String>,
}

/// One structural or document rule declared via `rule "<id>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleSpec {
    /// Unique rule identifier (for example `rust/no-escaped-quote`).
    pub id: String,
    /// Tree-sitter language key, when targeting a source language.
    pub lang: Option<String>,
    /// File glob filter when targeting documents or restricted paths.
    pub files: Vec<String>,
    /// AST node or document selector (`string_literal`, `workflow.step`).
    pub on: Option<String>,
    /// Structural pattern string for pure native matching.
    pub pattern: Option<String>,
    /// Severity level (`error` by default).
    pub severity: Severity,
    /// Default diagnostic message.
    pub message: Option<String>,
    /// Per-rule allow list (symbols, names, paths, or regex patterns).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Whether the rule registered a Luau `match` callback (not run in Phase
    /// 1).
    pub has_callback: bool,
    /// Source file that registered this rule.
    pub defined_in: String,
}

/// One check declared via `check "<id>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckSpec {
    /// Unique check identifier.
    pub id: String,
    /// Optional OS gate (`macos` or `linux`).
    pub os: Option<TargetOs>,
    /// File globs that activate this check.
    pub globs: Vec<String>,
    /// External `mise` tools required when this check runs.
    pub tools: Vec<String>,
    /// Optional external command argv (`cmd = { ... }`).
    pub cmd: Vec<String>,
    /// Whether a Luau `run` callback was registered (never executed in Phase
    /// 1).
    pub has_run: bool,
    /// Whether a Luau `fix` callback was registered (never executed in Phase
    /// 1).
    pub has_fix: bool,
    /// Source file that registered this check.
    pub defined_in: String,
}

/// One external `--config` tool adapter declared via `tool "<id>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolAdapterSpec {
    /// Adapter identifier (for example `typos` or `hakkiri`).
    pub id: String,
    /// Executable binary name.
    pub bin: String,
    /// File globs triggering this adapter.
    pub globs: Vec<String>,
    /// Source file that registered this adapter.
    pub defined_in: String,
}

/// One monorepo component declared via `component "<name>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComponentSpec {
    /// Component name (for example `cli` or `worker`).
    pub name: String,
    /// Relative path inside the repository.
    pub path: String,
    /// Packs enabled for this component.
    pub packs: Vec<String>,
    /// Source file that registered this component.
    pub defined_in: String,
}

/// One named execution profile declared via `profile "<name>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileSpec {
    /// Profile name (`pre-push`, `ci`, etc.).
    pub name: String,
    /// Optional OS gate for the profile.
    pub os: Option<TargetOs>,
    /// Optional output format (`terminal` or `github`).
    pub format: Option<String>,
    /// Check, rule, or pack selectors to run.
    pub run: Vec<String>,
}

/// One toggleable overlay declared via `overlay "<name>" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OverlaySpec {
    /// Overlay name (`strict`, etc.).
    pub name: String,
    /// Disabled rule or check IDs added by this overlay.
    pub disable: Vec<String>,
    /// Extra check IDs enabled by this overlay.
    pub run: Vec<String>,
}

/// Immutable output of Phase 1 planning.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Plan {
    /// Source files evaluated in deterministic order.
    pub sources: Vec<String>,
    /// Combined BLAKE3 digest of `.luaurc`, discovered sources, and required
    /// modules.
    pub config_digest: String,
    /// Elapsed Phase 1 planning time in microseconds.
    pub elapsed_micros: u64,
    /// Top-level repository settings.
    pub repo: RepoSettings,
    /// Optional release binary-size budget overrides declared in Phase 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_budget: Option<SizeBudgetOverride>,
    /// Unified ordered ignore list and audit levels.
    #[serde(default)]
    pub ignore: IgnoreConfig,
    /// Inline suppression directive settings.
    #[serde(default)]
    pub disable_config: DisableConfig,
    /// Per-file syntax-error circuit-breaker caps.
    #[serde(default)]
    pub sanity: SanityConfig,
    /// Count-ratchet suppression settings.
    #[serde(default)]
    pub suppressions: SuppressionsConfig,
    /// Enabled pack references (`@std/...`, etc.).
    pub packs: Vec<String>,
    /// Disabled rule or check IDs.
    pub disabled: BTreeSet<String>,
    /// Per-rule or per-tool JSON overrides declared via `configure "<id>" { ...
    /// }`.
    pub overrides: BTreeMap<String, Value>,
    /// Registered structural and document rules.
    pub rules: Vec<RuleSpec>,
    /// Registered custom checks.
    pub checks: Vec<CheckSpec>,
    /// Registered Tier 3 tool adapters.
    pub tools: Vec<ToolAdapterSpec>,
    /// Registered monorepo components.
    pub components: Vec<ComponentSpec>,
    /// Named profiles keyed by name.
    pub profiles: BTreeMap<String, ProfileSpec>,
    /// Named overlays keyed by name.
    pub overlays: BTreeMap<String, OverlaySpec>,
}

/// Filter options applied to a [`Plan`] when resolving active checks and tools.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PlanFilter {
    /// Optional profile name (`--profile`).
    pub profile: Option<String>,
    /// Optional component name (`--component`).
    pub component: Option<String>,
    /// Optional overlay name (`--overlay`).
    pub overlay: Option<String>,
    /// Optional host OS filter.
    pub host_os: Option<TargetOs>,
}

impl Plan {
    /// Resolves tunable LSP debounce and peer-guard settings from
    /// `configure "lsp" { ... }`.
    #[must_use]
    pub fn resolve_lsp_policy(&self) -> LspPolicyConfig {
        let mut cfg = LspPolicyConfig::default();
        if let Some(val) = self.overrides.get("lsp") {
            if let Some(ms) = val.get("debounce_ms").and_then(Value::as_u64) {
                cfg.debounce_ms = ms;
            }
            if let Some(skip) = val
                .get("skip_peers_on_syntax_error")
                .and_then(Value::as_bool)
            {
                cfg.skip_peers_on_syntax_error = skip;
            }
        }
        cfg
    }

    /// Resolves tunable 5-signal baseline tiebreak settings from
    /// `configure "baseline" { ... }`.
    #[must_use]
    pub fn resolve_tiebreak_config(&self) -> TiebreakConfig {
        let mut cfg = TiebreakConfig::default();
        if let Some(val) = self.overrides.get("baseline") {
            if let Some(floor) = val.get("dice_lcs_floor").and_then(Value::as_f64) {
                cfg.dice_lcs_floor = floor;
            }
            if let Some(lw) = val.get("line_weight").and_then(Value::as_f64) {
                cfg.line_weight = lw;
            }
            if let Some(cw) = val.get("context_weight").and_then(Value::as_f64) {
                cfg.context_weight = cw;
            }
        }
        cfg
    }

    /// Resolves the active [`SizeBudgetConfig`] from `size_budget { ... }`
    /// and `configure "size-budget" { ... }` overrides layered on top of
    /// defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when a `configure "size-budget"` override
    /// contains invalid types or unknown fields.
    pub fn resolve_size_budget(&self) -> Result<SizeBudgetConfig, KibanError> {
        let mut merged = SizeBudgetOverride::default();
        if let Some(val) = self
            .overrides
            .get("size-budget")
            .or_else(|| self.overrides.get("size_budget"))
        {
            let cfg: SizeBudgetOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::Plan(format!("invalid size-budget override: {err}")))?;
            merged.merge_from(&cfg);
        }
        if let Some(direct) = &self.size_budget {
            merged.merge_from(direct);
        }
        Ok(merged.resolve())
    }

    /// Returns active callback-backed checks for `host_os` excluding disabled
    /// check IDs.
    pub fn active_callback_checks(
        &self,
        host_os: Option<TargetOs>,
    ) -> impl Iterator<Item = &CheckSpec> {
        self.checks
            .iter()
            .filter(|check| check.has_run && !self.disabled.contains(&check.id))
            .filter(move |check| match (check.os, host_os) {
                (Some(check_os), Some(current)) => check_os == current,
                (None, _) | (_, None) => true,
            })
    }

    /// Resolves the sorted, deduplicated list of external `mise` tools required
    /// by active checks.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] if `filter` names an unknown profile,
    /// component, or overlay.
    pub fn required_tools(&self, filter: &PlanFilter) -> Result<Vec<String>, KibanError> {
        let mut disabled = self.disabled.clone();
        let overlay = filter
            .overlay
            .as_deref()
            .map(|name| {
                self.overlays
                    .get(name)
                    .ok_or_else(|| KibanError::Plan(format!("unknown overlay {name:?}")))
            })
            .transpose()?;
        if let Some(ov) = overlay {
            disabled.extend(ov.disable.iter().cloned());
        }

        let component = filter
            .component
            .as_deref()
            .map(|name| {
                self.components
                    .iter()
                    .find(|c| c.name == name)
                    .ok_or_else(|| KibanError::Plan(format!("unknown component {name:?}")))
            })
            .transpose()?;

        let mut selected: Option<BTreeSet<&str>> = match &filter.profile {
            Some(name) => {
                let profile = self
                    .profiles
                    .get(name)
                    .ok_or_else(|| KibanError::Plan(format!("unknown profile {name:?}")))?;
                if let (Some(profile_os), Some(host_os)) = (profile.os, filter.host_os)
                    && profile_os != host_os
                {
                    return Ok(Vec::new());
                }
                if profile.run.iter().any(|entry| entry == "all") {
                    None
                } else {
                    Some(profile.run.iter().map(String::as_str).collect())
                }
            }
            None => None,
        };

        if let Some(ov) = overlay {
            if ov.run.iter().any(|entry| entry == "all") {
                selected = None;
            } else if let Some(set) = &mut selected {
                set.extend(ov.run.iter().map(String::as_str));
            }
        }

        let mut needed = BTreeSet::new();
        for check in &self.checks {
            if disabled.contains(&check.id) {
                continue;
            }
            if let (Some(check_os), Some(host_os)) = (check.os, filter.host_os)
                && check_os != host_os
            {
                continue;
            }
            if !matches_component(&check.globs, &check.defined_in, component) {
                continue;
            }
            if let Some(set) = &selected
                && !set.contains(check.id.as_str())
            {
                continue;
            }
            needed.extend(check.tools.iter().cloned());
        }

        for adapter in &self.tools {
            if disabled.contains(&adapter.id) {
                continue;
            }
            if !matches_component(&adapter.globs, &adapter.defined_in, component) {
                continue;
            }
            if let Some(set) = &selected
                && !set.contains(adapter.id.as_str())
                && !set.contains("lint")
            {
                continue;
            }
            needed.insert(adapter.bin.clone());
        }

        Ok(needed.into_iter().collect())
    }
}

fn matches_component(
    globs: &[String],
    defined_in: &str,
    component: Option<&ComponentSpec>,
) -> bool {
    let Some(comp) = component else {
        return true;
    };
    let prefix = comp.path.trim_start_matches("./").trim_matches('/');
    if prefix.is_empty() || prefix == "." || globs.is_empty() {
        return true;
    }
    let defined = defined_in.trim_start_matches("./");
    if path_under_prefix(defined, prefix) {
        return true;
    }
    globs.iter().any(|glob| {
        let normalized = glob.trim_start_matches("./");
        normalized.starts_with("**")
            || normalized.starts_with('*')
            || path_under_prefix(normalized, prefix)
    })
}

fn path_under_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}
