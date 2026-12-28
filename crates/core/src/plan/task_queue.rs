//! Config types for suppression task-queue validation and Phase-2 task
//! resolvers.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    AuditLevel, GuardToggle,
    overlay::{deserialize_luau_vec, deserialize_optional_luau_vec},
};
use crate::error::KibanError;

/// Default local task manifest path when `task_queue` is enabled without
/// explicit `sources`.
pub const DEFAULT_TASK_QUEUE_SOURCE: &str = "tasks.yaml";
/// Default dot-path to the task array inside a mapping manifest.
pub const DEFAULT_TASK_ITEMS_PATH: &str = "tasks";
/// Default field name for each task ID.
pub const DEFAULT_TASK_ID_FIELD: &str = "id";
/// Default field name for each task status string.
pub const DEFAULT_TASK_STATUS_FIELD: &str = "status";
/// Default field name for removal or acceptance notes.
pub const DEFAULT_TASK_CRITERIA_FIELD: &str = "acceptance_criteria";
/// Default status values considered open.
pub const DEFAULT_TASK_OPEN_STATUSES: &[&str] = &["open", "queued", "in_progress", "blocked"];
/// Default status values considered closed.
pub const DEFAULT_TASK_CLOSED_STATUSES: &[&str] = &["done", "closed", "cancelled", "wontfix"];

/// Validates a configured task manifest path.
///
/// # Errors
///
/// Returns [`KibanError::InvalidSetting`] when `raw` is empty or whitespace.
pub fn validate_task_source(raw: &str) -> Result<(), KibanError> {
    if raw.trim().is_empty() {
        return Err(KibanError::invalid_setting(
            "task_queue.sources",
            raw,
            "a non-empty YAML or JSON file path",
        ));
    }
    Ok(())
}

/// One task row returned by an optional Phase-2 Luau task resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTaskRow {
    /// Task ID (for example `T-104`).
    pub id: String,
    /// Raw status label from the resolver.
    pub status: String,
    /// Optional removal or acceptance criteria text.
    #[serde(default)]
    pub criteria_text: String,
    /// Logical source label shown in diagnostics (default `"luau-resolver"`).
    #[serde(default = "default_resolver_source")]
    pub source_path: String,
    /// Optional 1-indexed line number in the backing snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

fn default_resolver_source() -> String {
    "luau-resolver".to_owned()
}

/// Configurable field and status mapping for YAML and JSON task manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskQueueSchema {
    /// Dot-path to the task array (`None` reads `"tasks"` or a root list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_path: Option<String>,
    /// Field name or dot-path for the task ID (default `"id"`).
    pub id_field: String,
    /// Field name or dot-path for the task status (default `"status"`).
    pub status_field: String,
    /// Field name or dot-path for removal notes (default
    /// `"acceptance_criteria"`).
    pub criteria_field: String,
    /// Status labels treated as open.
    #[serde(deserialize_with = "deserialize_luau_vec")]
    pub open_statuses: Vec<String>,
    /// Status labels treated as closed.
    #[serde(deserialize_with = "deserialize_luau_vec")]
    pub closed_statuses: Vec<String>,
}

impl Default for TaskQueueSchema {
    fn default() -> Self {
        Self {
            items_path: None,
            id_field: DEFAULT_TASK_ID_FIELD.to_owned(),
            status_field: DEFAULT_TASK_STATUS_FIELD.to_owned(),
            criteria_field: DEFAULT_TASK_CRITERIA_FIELD.to_owned(),
            open_statuses: default_open_statuses(),
            closed_statuses: default_closed_statuses(),
        }
    }
}

impl TaskQueueSchema {
    /// Returns `true` when `status` is open according to `closed_statuses` and
    /// `open_statuses` (ASCII case-insensitive).
    ///
    /// Explicit `closed_statuses` win over `open_statuses`, and statuses
    /// outside `open_statuses` count as closed.
    #[must_use]
    pub fn is_open_status(&self, status: &str) -> bool {
        let trimmed = status.trim();
        let is_closed = self
            .closed_statuses
            .iter()
            .any(|candidate| candidate.trim().eq_ignore_ascii_case(trimmed));
        if is_closed {
            return false;
        }
        self.open_statuses
            .iter()
            .any(|candidate| candidate.trim().eq_ignore_ascii_case(trimmed))
    }

    /// Validates non-empty schema field names.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidOption`] when any required field name is
    /// blank.
    pub fn validate(&self) -> Result<(), KibanError> {
        for (key, val) in [
            ("id_field", self.id_field.as_str()),
            ("status_field", self.status_field.as_str()),
            ("criteria_field", self.criteria_field.as_str()),
        ] {
            if val.trim().is_empty() {
                return Err(KibanError::invalid_option(
                    "task_queue.schema",
                    key,
                    "must not be empty",
                ));
            }
        }
        Ok(())
    }
}

fn default_open_statuses() -> Vec<String> {
    DEFAULT_TASK_OPEN_STATUSES
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

fn default_closed_statuses() -> Vec<String> {
    DEFAULT_TASK_CLOSED_STATUSES
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

/// CLI overrides layered onto [`TaskQueueConfig`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskQueueOverride {
    /// Explicit `--task-queue` (`ForceOn`) or `--no-task-queue` (`ForceOff`).
    pub toggle: GuardToggle,
    /// Repeatable `--task-source <PATH>` paths replacing configured sources
    /// when non-empty.
    pub sources: Vec<String>,
}

/// Suppression task-queue validation settings declared via `task_queue { ... }`
/// or `configure "task_queue" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskQueueConfig {
    /// Explicit enable toggle (`None` auto-enables when non-empty `sources` or
    /// a Phase-2 resolver is configured).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Local YAML or JSON manifest paths (`None` defaults to `["tasks.yaml"]`
    /// when enabled without a Phase-2 resolver).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_luau_vec"
    )]
    pub sources: Option<Vec<String>>,
    /// Manifest field path and status mapping schema.
    pub schema: TaskQueueSchema,
    /// Audit level when a suppression cites an unknown task ID (default
    /// `error`).
    pub on_unknown_task: AuditLevel,
    /// Audit level when a suppression cites a closed task (default `error`).
    pub on_closed_task: AuditLevel,
    /// Audit level when an open task lacks removal criteria (default `ignore`).
    pub on_missing_removal_criteria: AuditLevel,
    /// Optional regex checked against the task's criteria text (defaults to
    /// matching the suppression's rule ID or file path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_criteria_pattern: Option<String>,
    /// Rule IDs or globs whose inline disables must cite a valid task link.
    #[serde(default, deserialize_with = "deserialize_luau_vec")]
    pub require_task_for_rules: Vec<String>,
    /// Require a task link on root and nested ignore entries (default `false`).
    pub require_task_on_ignore: bool,
    /// Audit level when a configured manifest file is missing (default
    /// `error`).
    pub on_missing_source: AuditLevel,
    /// True when a Phase-2 Luau `resolve` callback was registered in Phase 1.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_resolver: bool,
}

impl Default for TaskQueueConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            sources: None,
            schema: TaskQueueSchema::default(),
            on_unknown_task: AuditLevel::Error,
            on_closed_task: AuditLevel::Error,
            on_missing_removal_criteria: AuditLevel::Ignore,
            removal_criteria_pattern: None,
            require_task_for_rules: Vec::new(),
            require_task_on_ignore: false,
            on_missing_source: AuditLevel::Error,
            has_resolver: false,
        }
    }
}

/// Partial override payload accepted by `configure "task_queue" { ... }`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TaskQueueJsonPatch {
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_optional_luau_vec")]
    sources: Option<Vec<String>>,
    schema: Option<TaskQueueSchemaPatch>,
    on_unknown_task: Option<AuditLevel>,
    on_closed_task: Option<AuditLevel>,
    on_missing_removal_criteria: Option<AuditLevel>,
    removal_criteria_pattern: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_luau_vec")]
    require_task_for_rules: Option<Vec<String>>,
    require_task_on_ignore: Option<bool>,
    on_missing_source: Option<AuditLevel>,
}

const SCHEMA_SHORTHAND_KEYS: &[&str] = &[
    "items_path",
    "id_field",
    "status_field",
    "criteria_field",
    "open_statuses",
    "closed_statuses",
];

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TaskQueueSchemaPatch {
    items_path: Option<String>,
    id_field: Option<String>,
    status_field: Option<String>,
    criteria_field: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_luau_vec")]
    open_statuses: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_luau_vec")]
    closed_statuses: Option<Vec<String>>,
}

impl TaskQueueSchemaPatch {
    fn apply(self, schema: &mut TaskQueueSchema) {
        if let Some(items_path) = self.items_path {
            schema.items_path = Some(items_path);
        }
        if let Some(id_field) = self.id_field {
            schema.id_field = id_field;
        }
        if let Some(status_field) = self.status_field {
            schema.status_field = status_field;
        }
        if let Some(criteria_field) = self.criteria_field {
            schema.criteria_field = criteria_field;
        }
        if let Some(open_statuses) = self.open_statuses {
            schema.open_statuses = open_statuses;
        }
        if let Some(closed_statuses) = self.closed_statuses {
            schema.closed_statuses = closed_statuses;
        }
    }
}

impl TaskQueueConfig {
    /// Returns `true` when task-queue validation is active.
    ///
    /// Disabled by default unless `enabled = true`, non-empty `sources` are
    /// configured, or a Phase-2 resolver hook is registered.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or_else(|| {
            self.sources.as_ref().is_some_and(|list| !list.is_empty()) || self.has_resolver
        })
    }

    /// Returns the ordered local manifest paths to load when enabled.
    ///
    /// When `sources` is unset, returns `["tasks.yaml"]` unless a Phase-2
    /// resolver is registered with no local manifest configured.
    #[must_use]
    pub fn effective_sources(&self) -> Vec<String> {
        match &self.sources {
            Some(list) => list.clone(),
            None if self.has_resolver => Vec::new(),
            None => vec![DEFAULT_TASK_QUEUE_SOURCE.to_owned()],
        }
    }

    /// Applies CLI flag overrides on top of this config and validates fields.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when an override path is empty or config
    /// validation fails.
    pub fn apply_cli_override(&mut self, ov: &TaskQueueOverride) -> Result<(), KibanError> {
        if !ov.sources.is_empty() {
            for src in &ov.sources {
                validate_task_source(src)?;
            }
            self.sources = Some(ov.sources.clone());
        }
        match ov.toggle {
            GuardToggle::ForceOn => self.enabled = Some(true),
            GuardToggle::ForceOff => self.enabled = Some(false),
            GuardToggle::Inherit => {
                if !ov.sources.is_empty() {
                    self.enabled = Some(true);
                }
            }
        }
        self.validate()
    }

    /// Merges a JSON override table from `configure "task_queue" { ... }` onto
    /// `self` and validates the resulting config.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the override table has unknown keys, bad
    /// types, or empty required fields.
    pub fn apply_json_override(&mut self, val: &Value) -> Result<(), KibanError> {
        let Some(source_map) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "task_queue",
                "override",
                "must be a table",
            ));
        };
        let mut top_map = Map::new();
        let mut flat_schema_map = Map::new();
        for (key, entry) in source_map {
            if SCHEMA_SHORTHAND_KEYS.contains(&key.as_str()) {
                flat_schema_map.insert(key.clone(), entry.clone());
            } else {
                top_map.insert(key.clone(), entry.clone());
            }
        }
        let patch: TaskQueueJsonPatch = serde_json::from_value(Value::Object(top_map))
            .map_err(|err| KibanError::parse("task_queue override", err))?;
        let flat_schema: TaskQueueSchemaPatch =
            serde_json::from_value(Value::Object(flat_schema_map))
                .map_err(|err| KibanError::parse("task_queue schema override", err))?;
        if let Some(enabled) = patch.enabled {
            self.enabled = Some(enabled);
        }
        if let Some(sources) = patch.sources {
            self.sources = Some(sources);
        }
        if let Some(schema_patch) = patch.schema {
            schema_patch.apply(&mut self.schema);
        }
        flat_schema.apply(&mut self.schema);
        if let Some(level) = patch.on_unknown_task {
            self.on_unknown_task = level;
        }
        if let Some(level) = patch.on_closed_task {
            self.on_closed_task = level;
        }
        if let Some(level) = patch.on_missing_removal_criteria {
            self.on_missing_removal_criteria = level;
        }
        if let Some(pattern) = patch.removal_criteria_pattern {
            self.removal_criteria_pattern = (!pattern.trim().is_empty()).then_some(pattern);
        }
        if let Some(rules) = patch.require_task_for_rules {
            self.require_task_for_rules = rules;
        }
        if let Some(flag) = patch.require_task_on_ignore {
            self.require_task_on_ignore = flag;
        }
        if let Some(level) = patch.on_missing_source {
            self.on_missing_source = level;
        }
        self.validate()
    }

    /// Validates all configured paths, schema fields, and rule globs.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when any field is empty or invalid.
    pub fn validate(&self) -> Result<(), KibanError> {
        self.schema.validate()?;
        if let Some(sources) = &self.sources {
            for src in sources {
                validate_task_source(src)?;
            }
        }
        for rule_pat in &self.require_task_for_rules {
            if rule_pat.trim().is_empty() {
                return Err(KibanError::invalid_option(
                    "task_queue",
                    "require_task_for_rules",
                    "patterns must not be empty",
                ));
            }
        }
        Ok(())
    }
}
