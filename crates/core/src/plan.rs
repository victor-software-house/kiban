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
mod task_queue;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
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
    overlay::{MergeField, MergedMap},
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
use crate::{define_overlay_struct, error::KibanError, pack::STRICT_PACKS};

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
    /// Returns [`KibanError::InvalidSetting`] when the string is not a
    /// recognized severity.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "off" => Ok(Self::Off),
            other => Err(KibanError::invalid_setting(
                "severity",
                other,
                r#""error", "warn", or "off""#,
            )),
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
    /// Returns [`KibanError::InvalidSetting`] for unsupported OS names.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "macos" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(KibanError::invalid_setting(
                "os",
                other,
                r#""macos" or "linux""#,
            )),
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

impl Plan {
    /// Returns `true` when opt-in strict error promotion is active via
    /// `repo { strict = true }` or `@std/strict-gates`.
    #[must_use]
    pub fn is_strict(&self) -> bool {
        self.repo.strict
            || self
                .packs
                .iter()
                .any(|pack| STRICT_PACKS.contains(&pack.as_str()))
    }

    /// Resolves tunable LSP debounce and peer-guard settings from
    /// `configure "lsp" { ... }`.
    #[must_use]
    pub fn resolve_lsp_policy(&self) -> LspPolicyConfig {
        self.overrides
            .get("lsp")
            .map_or_else(LspPolicyConfig::default, deserialize_fields_best_effort)
    }

    /// Resolves tunable 5-signal baseline tiebreak settings from
    /// `configure "baseline" { ... }`.
    #[must_use]
    pub fn resolve_tiebreak_config(&self) -> TiebreakConfig {
        self.overrides
            .get("baseline")
            .map_or_else(TiebreakConfig::default, deserialize_fields_best_effort)
    }

    /// Resolves git co-change and migration guard settings from
    /// `configure "history" { ... }`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the `history` override table contains
    /// unknown keys, invalid types, or out-of-range thresholds.
    pub fn resolve_history_config(&self) -> Result<HistoryConfig, KibanError> {
        HistoryConfig::from_plan(self)
    }

    /// Resolves `refactor.extract_to_file` settings from `configure "refactor"`
    /// and `configure "refactor.extract_to_file"` overrides.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when an override has unknown keys, wrong types,
    /// or invalid enum values.
    pub fn resolve_extract_to_file_config(&self) -> Result<ExtractToFileConfig, KibanError> {
        let mut cfg = ExtractToFileConfig::default();
        if let Some(raw_refactor) = self.overrides.get("refactor")
            && let Some(nested) = raw_refactor
                .as_object()
                .and_then(|o| o.get("extract_to_file"))
        {
            cfg.apply_json_override(nested)?;
        }
        if let Some(raw_direct) = self
            .overrides
            .get("refactor.extract_to_file")
            .or_else(|| self.overrides.get("refactor/extract-to-file"))
        {
            cfg.apply_json_override(raw_direct)?;
        }
        Ok(cfg)
    }

    /// Resolves dynamic Tree-sitter grammar settings from `grammars { ... }`,
    /// `configure "grammars" { ... }`, and CLI overrides.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the grammar configuration contains unknown
    /// fields, invalid language IDs, or malformed SHA-256 digests.
    pub fn resolve_grammars_config(
        &self,
        cli: &GrammarsCliOverrides,
    ) -> Result<GrammarsConfig, KibanError> {
        GrammarsConfig::from_plan_with_cli(self, cli)
    }

    /// Resolves the active [`SizeBudgetConfig`] from `size_budget { ... }`
    /// and `configure "size-budget" { ... }` overrides layered on top of
    /// defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Parse`] when a `configure "size-budget"` override
    /// contains invalid types or unknown fields.
    pub fn resolve_size_budget(&self) -> Result<SizeBudgetConfig, KibanError> {
        let mut merged = SizeBudgetOverride::default();
        if let Some(val) = self
            .overrides
            .get("size-budget")
            .or_else(|| self.overrides.get("size_budget"))
        {
            let cfg: SizeBudgetOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("size-budget override", err))?;
            merged.merge_from(&cfg);
        }
        if let Some(direct) = &self.size_budget {
            merged.merge_from(direct);
        }
        Ok(merged.resolve())
    }

    /// Resolves the active [`ArtifactsConfig`] by layering `artifacts { ... }`
    /// on top of `configure "artifacts" { ... }` and validating all mappings
    /// and byte caps.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when a `configure "artifacts"` override cannot
    /// be parsed or when any mapping or byte cap is invalid.
    pub fn resolve_artifacts(&self) -> Result<ArtifactsConfig, KibanError> {
        let mut merged = match self.overrides.get("artifacts") {
            Some(val) => ArtifactsLayer::from_json(val)?,
            None => ArtifactsLayer::default(),
        };
        merged.merge_from(&self.artifacts);
        merged.resolve()
    }

    /// Resolves the active [`ImportsConfig`] from `configure "imports"`,
    /// `configure "imports.organize"`, `configure "imports.auto_import"`,
    /// `configure "organize_imports"`, and direct Phase 1 `organize_imports`
    /// declarations layered over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when any override contains unknown fields, bad
    /// value types, or out-of-range numeric settings.
    pub fn resolve_imports_config(&self) -> Result<ImportsConfig, KibanError> {
        let mut merged = ImportsOverride::default();
        if let Some(val) = self.overrides.get("imports") {
            let parsed = ImportsOverride::from_flat_organize_json(val)?;
            merged.merge_from(&parsed);
        }
        if let Some(val) = self.overrides.get("imports.organize") {
            let organize: OrganizeImportsOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("imports.organize override", err))?;
            merged.merge_from(&ImportsOverride {
                organize: Some(organize),
                auto_import: None,
            });
        }
        if let Some(val) = self.overrides.get("imports.auto_import") {
            let auto_import: AutoImportOverride = serde_json::from_value(val.clone())
                .map_err(|err| KibanError::parse("imports.auto_import override", err))?;
            merged.merge_from(&ImportsOverride {
                organize: None,
                auto_import: Some(auto_import),
            });
        }
        if let Some(val) = self.overrides.get("organize_imports") {
            let parsed = ImportsOverride::from_flat_organize_json(val)?;
            merged.merge_from(&parsed);
        }
        if let Some(direct) = &self.imports {
            merged.merge_from(direct);
        }
        merged.resolve()
    }

    /// Layers CLI/environment organize-imports flags on top of this plan so
    /// `kiban check`, `kiban fix`, and buffer formatters see one unified
    /// configuration.
    pub fn apply_organize_imports_cli_override(&mut self, cli: OrganizeImportsOverride) {
        if cli == OrganizeImportsOverride::default() {
            return;
        }
        let next = ImportsOverride {
            organize: Some(cli),
            auto_import: None,
        };
        self.imports
            .get_or_insert_with(ImportsOverride::default)
            .merge_from(&next);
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
    /// Returns [`KibanError::UnknownReference`] if `filter` names an unknown
    /// profile, component, or overlay.
    pub fn required_tools(&self, filter: &PlanFilter) -> Result<Vec<String>, KibanError> {
        let mut disabled = self.disabled.clone();
        let overlay = filter
            .overlay
            .as_deref()
            .map(|name| {
                self.overlays
                    .get(name)
                    .ok_or_else(|| KibanError::unknown_reference("overlay", name))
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
                    .ok_or_else(|| KibanError::unknown_reference("component", name))
            })
            .transpose()?;

        let mut selected: Option<BTreeSet<&str>> = match &filter.profile {
            Some(name) => {
                let profile = self
                    .profiles
                    .get(name)
                    .ok_or_else(|| KibanError::unknown_reference("profile", name.as_str()))?;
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
    component.is_none_or(|comp| {
        let prefix = comp.path.trim_start_matches("./").trim_matches('/');
        let defined = defined_in.trim_start_matches("./");
        prefix.is_empty()
            || prefix == "."
            || globs.is_empty()
            || path_under_prefix(defined, prefix)
            || globs.iter().any(|glob| {
                let normalized = glob.trim_start_matches("./");
                normalized.starts_with("**")
                    || normalized.starts_with('*')
                    || path_under_prefix(normalized, prefix)
            })
    })
}

fn path_under_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn deserialize_fields_best_effort<T>(val: &Value) -> T
where
    T: Default + Serialize + DeserializeOwned,
{
    serde_json::from_value::<T>(val.clone()).unwrap_or_else(|_| {
        let (Some(map), Ok(mut base)) = (val.as_object(), serde_json::to_value(T::default()))
        else {
            return T::default();
        };
        for (key, field_val) in map {
            let mut candidate = base.clone();
            if let Some(obj) = candidate.as_object_mut() {
                obj.insert(key.clone(), field_val.clone());
            }
            if serde_json::from_value::<T>(candidate.clone()).is_ok() {
                base = candidate;
            }
        }
        serde_json::from_value(base).unwrap_or_default()
    })
}
