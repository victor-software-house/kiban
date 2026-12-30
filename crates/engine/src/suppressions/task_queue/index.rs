//! Content-hash cached YAML and JSON task manifest loader and [`TaskIndex`].

mod parse;

use std::{collections::BTreeMap, fs, path::Path};

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{AuditLevel, ResolvedTaskRow, Severity, TaskQueueConfig, TaskQueueSchema},
};

use self::parse::{hash_schema, normalize_source_key, parse_manifest_records, resolve_source_path};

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

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}

fn missing_source_diag(source: &str, severity: Severity) -> Diagnostic {
    Diagnostic::builder()
        .rule_id(MISSING_TASK_SOURCE_RULE)
        .path(source)
        .span(Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        })
        .severity(severity)
        .message(format!("task queue manifest {source:?} does not exist"))
        .note(r#"Create the task manifest, point `task_queue.sources` / `--task-source` at an existing file, or set `on_missing_source = "ignore"`."#)
        .build()
}

fn manifest_error_diag(source: &str, err: &KibanError) -> Diagnostic {
    Diagnostic::builder()
        .rule_id(INVALID_TASK_MANIFEST_RULE)
        .path(source)
        .span(Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        })
        .severity(Severity::Error)
        .message(format!("failed to load task manifest {source:?}: {err}"))
        .note("Fix the manifest syntax or adjust `task_queue.schema` field names and `items_path`.")
        .build()
}
