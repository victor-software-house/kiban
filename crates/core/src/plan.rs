//! Immutable Phase 1 execution plan types and profile filtering.

mod artifacts;
mod baseline;
mod edit_plan;
mod extract_file;
mod grammars;
mod health;
mod history;
mod imports;
mod overlay;
mod policy;
mod resolve;
mod task_queue;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use bok::EnumStr;
use serde::Serialize;
use serde_json::Value;

pub use self::{
    artifacts::{
        ArtifactsCliOverrides, ArtifactsConfig, ArtifactsLayer, CompilerJsonFormat,
        CompilerJsonMapping, CompilerJsonSpec, DEFAULT_MAX_ARTIFACT_BYTES,
    },
    baseline::{
        BaselineMatchTier, BaselineRow, DEFAULT_CONTEXT_WEIGHT, DEFAULT_DICE_LCS_FLOOR,
        DEFAULT_LINE_WEIGHT, ShapeTraits, StructuralBaseline, TiebreakConfig, weighted_dice_lcs,
    },
    edit_plan::{ByteEdit, DEFAULT_FIX_MIN_CONFIDENCE, EditApplyOutcome, EditPlan, FileEditPlan},
    extract_file::{
        BoundaryEnforcement, ExtractToFileConfig, ReexportPolicy, VisibilityPromotion,
        default_header_patterns,
    },
    grammars::{
        DEFAULT_GRAMMAR_SYMBOL_PREFIX, DynamicGrammarMode, DynamicGrammarSpec, GrammarLibrarySpec,
        GrammarsCliOverrides, GrammarsConfig, GrammarsPatch, current_platform_key,
    },
    health::{
        DEFAULT_HALF_LIFE_DENSITY, DEFAULT_PRIOR_LINES, DEFAULT_PRIOR_RATE, HealthConfig,
        HealthReport, PillarEvidence, PillarScore, compute_health_score,
    },
    history::{
        CoChangeAllowPair, CoChangeConfig, DEFAULT_CO_CHANGE_WINDOW_COMMITS,
        DEFAULT_HEURISTIC_WINDOW_COMMITS, DEFAULT_MAX_FILES_PER_COMMIT,
        DEFAULT_MAX_REMAINING_REPORT, DEFAULT_MIGRATION_SCOPE, DEFAULT_MIN_CO_CHANGE_CONFIDENCE,
        DEFAULT_MIN_CO_CHANGE_COUNT, DEFAULT_MIN_HISTORY_COMMITS, DEFAULT_MIN_MIGRATED_SITES,
        EvidenceStatus, GuardToggle, HistoryCliOverrides, HistoryConfig, MigrationGuardConfig,
        MigrationRule,
    },
    imports::{
        AutoImportConfig, AutoImportOverride, AutoImportRankWeights, AutoImportRankWeightsOverride,
        DEFAULT_MIN_SORT_CONFIDENCE, DEFAULT_RANK_WEIGHT_CYCLE_PENALTY,
        DEFAULT_RANK_WEIGHT_DIRECT_MODULE, DEFAULT_RANK_WEIGHT_EXPLICIT,
        DEFAULT_RANK_WEIGHT_PATH_LENGTH, DEFAULT_RANK_WEIGHT_PROTECTED_ENTRYPOINT,
        ImportComparator, ImportGroupRule, ImportGroupStrategy, ImportSortMode, ImportsConfig,
        ImportsOverride, MAX_SORT_CONFIDENCE_CEIL, MIN_SORT_CONFIDENCE_FLOOR,
        OrganizeImportsConfig, OrganizeImportsOverride,
    },
    overlay::{MergeField, MergedMap, decode_json_override},
    policy::{
        AuditLevel, DEFAULT_DISABLE_PREFIX, DEFAULT_LSP_DEBOUNCE_MS,
        DEFAULT_NESTED_IGNORE_FILENAME, DEFAULT_NESTED_METADATA_KEYS,
        DEFAULT_SANITY_MAX_PER_RULE_PER_FILE, DEFAULT_SANITY_MAX_TOTAL_PER_FILE,
        DEFAULT_SUPPRESSIONS_PATH, DisableConfig, IgnoreConfig, IgnoreEntry, LspPolicyConfig,
        NestedIgnoreOverride, SanityConfig, SuppressionsConfig, validate_metadata_key,
        validate_nested_filename,
    },
    task_queue::{
        DEFAULT_TASK_CLOSED_STATUSES, DEFAULT_TASK_CRITERIA_FIELD, DEFAULT_TASK_ID_FIELD,
        DEFAULT_TASK_ITEMS_PATH, DEFAULT_TASK_OPEN_STATUSES, DEFAULT_TASK_QUEUE_SOURCE,
        DEFAULT_TASK_STATUS_FIELD, ResolvedTaskRow, TaskQueueConfig, TaskQueueOverride,
        TaskQueueSchema, validate_task_source,
    },
};
use crate::{define_overlay_struct, error::KibanError};

/// Diagnostic severity for a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "lowercase", copy, serde)]
pub enum Severity {
    /// Fails `kiban check`.
    Error,
    /// Reported without failing `kiban check`.
    #[bok(alias = "warning")]
    Warn,
    /// Disabled rule.
    Off,
}

impl Severity {
    /// Accepted Luau string literals for `Severity`.
    pub const LUAU_LITERALS: &[&str] = Self::ALL_NAMES;

    /// Parses a Luau severity string (`error`, `warn`, `warning`, or `off`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] when the string is not a
    /// recognized severity.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        Self::parse_str(raw).ok_or_else(|| {
            KibanError::invalid_setting("severity", raw, r#""error", "warn", or "off""#)
        })
    }
}

/// Operating system filter on a check or profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "lowercase", copy, serialize)]
pub enum TargetOs {
    /// macOS (`darwin`).
    Macos,
    /// Linux.
    Linux,
}

impl TargetOs {
    /// Accepted Luau string literals for `TargetOs`.
    pub const LUAU_LITERALS: &[&str] = Self::NAMES;

    /// Parses a Luau OS filter (`macos` or `linux`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] for unsupported OS names.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        Self::parse_str(raw)
            .ok_or_else(|| KibanError::invalid_setting("os", raw, r#""macos" or "linux""#))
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

define_overlay_struct! {
    /// Configurable release binary-size budget declared via `size_budget { ... }`
    /// or `configure "size-budget" { ... }`.
    pub struct SizeBudgetConfig / SizeBudgetOverride {
        /// Maximum allowed compressed binary size in bytes.
        pub compressed_max_bytes: u64 => u64 = DEFAULT_COMPRESSED_MAX_BYTES,
        /// Maximum allowed unpacked stripped binary size in bytes.
        pub unpacked_max_bytes: u64 => u64 = DEFAULT_UNPACKED_MAX_BYTES,
        /// Gzip compression level (`1` through `9`).
        pub compression_level: u8 => u8 = DEFAULT_COMPRESSION_LEVEL,
        /// Ratio (`0.0 < warn_ratio <= 1.0`) above which a headroom warning fires.
        pub warn_ratio: f64 => f64 = DEFAULT_SIZE_WARN_RATIO,
    }
}

impl SizeBudgetOverride {
    /// Merges non-empty fields from `other` onto `self`.
    pub fn merge_from(&mut self, other: &Self) {
        *self = self.clone().compose(other.clone());
    }

    /// Resolves a complete [`SizeBudgetConfig`] by layering `self` over
    /// defaults.
    #[must_use]
    pub fn resolve(&self) -> SizeBudgetConfig {
        SizeBudgetConfig::default().with_overlay(self.clone())
    }
}

/// Top-level repository settings declared via `repo { ... }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepoSettings {
    /// Default Git branch name (`main` when omitted).
    pub default_branch: Option<String>,
    /// Generated file globs skipped by linters.
    pub generated: Vec<String>,
    /// Opt-in strict error-promotion mode (`repo { strict = true }`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict: bool,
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
    /// Optional import organization and auto-import overrides declared in
    /// Phase 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imports: Option<ImportsOverride>,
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
    /// Offline artifact settings (`artifacts { ... }`).
    #[serde(default, skip_serializing_if = "ArtifactsLayer::is_empty")]
    pub artifacts: ArtifactsLayer,
    /// Suppression task-queue validation settings.
    #[serde(default)]
    pub task_queue: TaskQueueConfig,
    /// Dynamic Tree-sitter grammar loader configuration.
    #[serde(default, skip_serializing_if = "GrammarsConfig::is_default")]
    pub grammars: GrammarsConfig,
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
