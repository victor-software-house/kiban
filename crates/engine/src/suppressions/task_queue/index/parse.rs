//! Parses YAML and JSON task files and hashes schemas.

use std::path::{Path, PathBuf};

use blake3::Hasher;
use kiban_core::{
    error::KibanError,
    plan::{DEFAULT_TASK_ITEMS_PATH, ResolvedTaskRow, TaskQueueSchema},
    yaml::parse_yaml_to_json_strict,
};
use serde_json::Value;

use super::TaskRecord;

/// Parses one YAML or JSON task manifest into [`TaskRecord`] rows.
///
/// # Errors
///
/// Returns [`KibanError`] when the file is invalid YAML/JSON, `items_path` does
/// not resolve to an array, or a task item is missing required fields.
pub(super) fn parse_manifest_records(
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

pub(super) fn hash_schema(schema: &TaskQueueSchema) -> [u8; 32] {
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

pub(super) fn normalize_source_key(raw: &str) -> String {
    let posix = raw.replace('\\', "/");
    let mut trimmed = posix.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

pub(super) fn resolve_source_path(repo_root: &Path, source: &str) -> PathBuf {
    let candidate = Path::new(source);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        repo_root.join(candidate)
    }
}
