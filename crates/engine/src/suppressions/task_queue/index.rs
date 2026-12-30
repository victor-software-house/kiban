//! Content-hash cached YAML and JSON task manifest loader and [`TaskIndex`].

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use blake3::Hasher;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{
        AuditLevel, DEFAULT_TASK_ITEMS_PATH, ResolvedTaskRow, Severity, TaskQueueConfig,
        TaskQueueSchema,
    },
    yaml::parse_yaml_to_json_strict,
};
use serde_json::Value;

/// Rule ID emitted when a configured task manifest file does not exist.
pub const MISSING_TASK_SOURCE_RULE: &str = "kiban/missing-task-source";

/// Rule ID emitted when a configured task manifest fails to parse or decode.
pub const INVALID_TASK_MANIFEST_RULE: &str = "kiban/invalid-task-manifest";

/// Open or closed lifecycle state of one task item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Task is still active; linked suppressions remain valid.
    Open,
    /// Task is closed or outside `open_statuses`; linked suppressions must be
    /// removed.
    Closed,
}

/// Compact indexed record for one task from a local manifest or Phase-2
/// resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRecord {
    /// Underlying task row metadata (ID, status, criteria, source, line).
    pub row: ResolvedTaskRow,
    /// Classified open or closed state.
    pub state: TaskState,
}

impl TaskRecord {
    /// Classifies a [`ResolvedTaskRow`] into a [`TaskRecord`] using `schema`.
    #[must_use]
    pub fn from_row(row: ResolvedTaskRow, schema: &TaskQueueSchema) -> Self {
        let state = if schema.is_open_status(&row.status) {
            TaskState::Open
        } else {
            TaskState::Closed
        };
        Self { row, state }
    }
}

/// Indexed task map (`id -> TaskRecord`) built from local manifests and
/// optional Phase-2 resolver rows.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TaskIndex {
    records: BTreeMap<String, TaskRecord>,
}

impl TaskIndex {
    /// Creates an empty [`TaskIndex`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: BTreeMap::new(),
        }
    }

    /// Inserts or replaces one [`TaskRecord`] keyed by `record.row.id`.
    pub fn insert(&mut self, record: TaskRecord) {
        self.records.insert(record.row.id.clone(), record);
    }

    /// Looks up a task record by exact identifier.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&TaskRecord> {
        self.records.get(id)
    }

    /// Returns the number of indexed tasks.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when no tasks are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

/// Output of loading all configured manifests and resolver rows into a
/// [`TaskIndex`].
#[derive(Debug, Default, Clone)]
pub struct TaskIndexLoadResult {
    /// Combined task index across all valid sources and resolver rows.
    pub index: TaskIndex,
    /// Diagnostics for missing sources or malformed manifest files.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone)]
struct CachedManifest {
    content_hash: [u8; 32],
    schema_hash: [u8; 32],
    records: Vec<TaskRecord>,
}

/// Per-file BLAKE3 content-hash cache for YAML and JSON task manifests.
///
/// Editing one manifest file invalidates only that file's entry while leaving
/// other manifests cached.
#[derive(Debug, Default)]
pub struct TaskManifestCache {
    manifests: BTreeMap<String, CachedManifest>,
    live_overrides: BTreeMap<String, String>,
    rebuilds: usize,
}

impl TaskManifestCache {
    /// Creates an empty [`TaskManifestCache`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            manifests: BTreeMap::new(),
            live_overrides: BTreeMap::new(),
            rebuilds: 0,
        }
    }

    /// Returns how many times a manifest file was parsed (excluding cache
    /// hits).
    #[must_use]
    pub const fn rebuilds(&self) -> usize {
        self.rebuilds
    }

    /// Sets or clears an in-memory buffer for `source_path` (used by
    /// `kiban lsp` during live edits).
    pub fn set_live_override(&mut self, source_path: &str, content: Option<String>) {
        let key = normalize_source_key(source_path);
        match content {
            Some(text) => {
                self.live_overrides.insert(key, text);
            }
            None => {
                self.live_overrides.remove(&key);
            }
        }
    }

    /// Drops the cached entry for `source_path` so the next load re-parses it.
    pub fn invalidate(&mut self, source_path: &str) {
        let key = normalize_source_key(source_path);
        self.manifests.remove(&key);
    }

    /// Clears all cached manifests and live overrides.
    pub fn clear(&mut self) {
        self.manifests.clear();
        self.live_overrides.clear();
    }

    /// Loads every configured local manifest (reusing unchanged BLAKE3 entries)
    /// and merges optional Phase-2 resolver rows into a [`TaskIndex`].
    pub fn load_index(
        &mut self,
        repo_root: &Path,
        config: &TaskQueueConfig,
        extra_rows: &[ResolvedTaskRow],
    ) -> TaskIndexLoadResult {
        let mut out = TaskIndexLoadResult::default();
        let schema_hash = hash_schema(&config.schema);

        for source in config.effective_sources() {
            let key = normalize_source_key(&source);
            let raw_text = match self.read_source_text(repo_root, &source, &key) {
                Ok(Some(text)) => text,
                Ok(None) => {
                    self.manifests.remove(&key);
                    if let Some(sev) = audit_to_severity(config.on_missing_source) {
                        out.diagnostics.push(missing_source_diag(&source, sev));
                    }
                    continue;
                }
                Err(err) => {
                    self.manifests.remove(&key);
                    out.diagnostics.push(manifest_error_diag(&source, &err));
                    continue;
                }
            };

            let content_hash = *blake3::hash(raw_text.as_bytes()).as_bytes();
            if let Some(cached) = self.manifests.get(&key)
                && cached.content_hash == content_hash
                && cached.schema_hash == schema_hash
            {
                for record in &cached.records {
                    out.index.insert(record.clone());
                }
                continue;
            }

            match parse_manifest_records(&source, &raw_text, &config.schema) {
                Ok(records) => {
                    self.rebuilds += 1;
                    for record in &records {
                        out.index.insert(record.clone());
                    }
                    self.manifests.insert(
                        key,
                        CachedManifest {
                            content_hash,
                            schema_hash,
                            records,
                        },
                    );
                }
                Err(err) => {
                    self.manifests.remove(&key);
                    out.diagnostics.push(manifest_error_diag(&source, &err));
                }
            }
        }

        for row in extra_rows {
            out.index
                .insert(TaskRecord::from_row(row.clone(), &config.schema));
        }

        out
    }

    fn read_source_text(
        &self,
        repo_root: &Path,
        source: &str,
        key: &str,
    ) -> Result<Option<String>, KibanError> {
        self.live_overrides.get(key).map_or_else(
            || {
                let full = resolve_source_path(repo_root, source);
                if full.is_file() {
                    fs::read_to_string(&full)
                        .map(Some)
                        .map_err(|err| KibanError::io(&full, err))
                } else {
                    Ok(None)
                }
            },
            |live| Ok(Some(live.clone())),
        )
    }
}

/// Parses one YAML or JSON task manifest into [`TaskRecord`] rows.
///
/// # Errors
///
/// Returns [`KibanError`] when the file is invalid YAML/JSON, `items_path` does
/// not resolve to an array, or a task item is missing required fields.
pub(crate) fn parse_manifest_records(
    source_path: &str,
    raw_text: &str,
    schema: &TaskQueueSchema,
) -> Result<Vec<TaskRecord>, KibanError> {
    let doc = parse_manifest_document(source_path, raw_text)?;
    let rows = extract_task_rows(source_path, &doc, schema.items_path.as_deref())?;
    let lines: Vec<&str> = raw_text.lines().collect();
    let mut records = Vec::with_capacity(rows.len());
    let mut search_from = 0usize;

    for (idx, row) in rows.iter().enumerate() {
        let record = parse_task_row(source_path, idx, row, schema, &lines, &mut search_from)?;
        records.push(record);
    }
    Ok(records)
}

fn parse_manifest_document(source_path: &str, raw_text: &str) -> Result<Value, KibanError> {
    let lower = source_path.to_ascii_lowercase();
    let use_json = Path::new(&lower)
        .extension()
        .is_some_and(|ext| ext == "json")
        || (!Path::new(&lower)
            .extension()
            .is_some_and(|ext| ext == "yaml" || ext == "yml")
            && matches!(raw_text.trim_start().as_bytes().first(), Some(b'{' | b'[')));
    if use_json {
        serde_json::from_str(raw_text)
            .map_err(|err| KibanError::parse(format!("JSON task manifest {source_path}"), err))
    } else {
        parse_yaml_to_json_strict(raw_text)
            .map_err(|err| KibanError::parse(format!("YAML task manifest {source_path}"), err))
    }
}

fn extract_task_rows<'a>(
    source_path: &str,
    doc: &'a Value,
    items_path: Option<&str>,
) -> Result<&'a [Value], KibanError> {
    let target = match items_path.map(str::trim) {
        None => match doc {
            Value::Array(_) => doc,
            Value::Object(map) => map.get(DEFAULT_TASK_ITEMS_PATH).ok_or_else(|| {
                KibanError::invalid_option(
                    source_path,
                    "items_path",
                    format!("expected root list or `{DEFAULT_TASK_ITEMS_PATH}` array"),
                )
            })?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                return Err(KibanError::invalid_option(
                    source_path,
                    "items_path",
                    "expected YAML/JSON object or list",
                ));
            }
        },
        Some("" | ".") => doc,
        Some(dot_path) => walk_dot_path(doc, dot_path).ok_or_else(|| {
            KibanError::invalid_option(
                source_path,
                "items_path",
                format!("path `{dot_path}` not found in manifest"),
            )
        })?,
    };

    target
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| KibanError::invalid_option(source_path, "items_path", "expected a list"))
}

fn parse_task_row(
    source_path: &str,
    idx: usize,
    item: &Value,
    schema: &TaskQueueSchema,
    lines: &[&str],
    search_from: &mut usize,
) -> Result<TaskRecord, KibanError> {
    if !item.is_object() {
        return Err(KibanError::invalid_option(
            source_path,
            format!("item[{idx}]"),
            "expected a task object",
        ));
    }

    let id_val = walk_dot_path(item, &schema.id_field).ok_or_else(|| {
        KibanError::invalid_option(
            source_path,
            format!("item[{idx}].{}", schema.id_field),
            "missing task id field",
        )
    })?;
    let id = value_to_id(source_path, idx, &schema.id_field, id_val)?;

    let status_val = walk_dot_path(item, &schema.status_field).ok_or_else(|| {
        KibanError::invalid_option(
            source_path,
            format!("{id}.{}", schema.status_field),
            "missing task status field",
        )
    })?;
    let status = status_val
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            KibanError::invalid_option(
                source_path,
                format!("{id}.{}", schema.status_field),
                "expected non-empty status string",
            )
        })?
        .to_owned();

    let criteria_text =
        walk_dot_path(item, &schema.criteria_field).map_or_default(value_to_criteria_text);

    let line = locate_task_line(lines, &id, search_from);
    Ok(TaskRecord::from_row(
        ResolvedTaskRow {
            id,
            status,
            criteria_text,
            source_path: source_path.to_owned(),
            line,
        },
        schema,
    ))
}

fn walk_dot_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        cur = cur.as_object()?.get(segment)?;
    }
    Some(cur)
}

fn value_to_id(
    source_path: &str,
    idx: usize,
    field: &str,
    val: &Value,
) -> Result<String, KibanError> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(KibanError::invalid_option(
                    source_path,
                    format!("item[{idx}].{field}"),
                    "task id must not be empty",
                ));
            }
            Ok(trimmed.to_owned())
        }
        Value::Number(num) => Ok(num.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            Err(KibanError::invalid_option(
                source_path,
                format!("item[{idx}].{field}"),
                "expected string or number task id",
            ))
        }
    }
}

fn value_to_criteria_text(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|entry| match entry {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Null | Value::Array(_) | Value::Object(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Object(_) => val.to_string(),
    }
}

fn locate_task_line(lines: &[&str], id: &str, search_from: &mut usize) -> Option<usize> {
    let find_in = |start: usize| {
        lines
            .get(start..)
            .unwrap_or(&[])
            .iter()
            .position(|line| line.contains(id))
            .map(|offset| start + offset)
    };
    let found = find_in(*search_from).or_else(|| find_in(0))?;
    *search_from = found.saturating_add(1);
    Some(found + 1)
}

fn hash_schema(schema: &TaskQueueSchema) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(schema.items_path.as_deref().unwrap_or("").as_bytes());
    hasher.update(b"\0");
    hasher.update(schema.id_field.as_bytes());
    hasher.update(b"\0");
    hasher.update(schema.status_field.as_bytes());
    hasher.update(b"\0");
    hasher.update(schema.criteria_field.as_bytes());
    hasher.update(b"\0");
    for status in &schema.open_statuses {
        hasher.update(status.as_bytes());
        hasher.update(b",");
    }
    hasher.update(b"\0");
    for status in &schema.closed_statuses {
        hasher.update(status.as_bytes());
        hasher.update(b",");
    }
    *hasher.finalize().as_bytes()
}

pub(crate) fn normalize_source_key(raw: &str) -> String {
    let posix = raw.replace('\\', "/");
    let mut trimmed = posix.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

fn resolve_source_path(repo_root: &Path, source: &str) -> PathBuf {
    let candidate = Path::new(source);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        repo_root.join(candidate)
    }
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

fn missing_source_diag(source: &str, severity: Severity) -> Diagnostic {
    Diagnostic { rule_id: MISSING_TASK_SOURCE_RULE.to_owned(),
    path: source.to_owned(),
    span: Span {
        line: 1,
        column: 1,
        end_line: 1,
        end_column: 1,
        byte_start: 0,
        byte_end: 0,
    },
    severity,
    message: format!("task queue manifest {source:?} does not exist"),
    note: Some(
        r#"Create the task manifest, point `task_queue.sources` / `--task-source` at an existing file, or set `on_missing_source = "ignore"`."#
            .to_owned(),
    ),
    fix: None,
    related: Vec::new(), rich_message: None, rich_note: None }
}

fn manifest_error_diag(source: &str, err: &KibanError) -> Diagnostic {
    Diagnostic {
        rule_id: INVALID_TASK_MANIFEST_RULE.to_owned(),
        path: source.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message: format!("failed to load task manifest {source:?}: {err}"),
        note: Some(
            "Fix the manifest syntax or adjust `task_queue.schema` field names and `items_path`."
                .to_owned(),
        ),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
