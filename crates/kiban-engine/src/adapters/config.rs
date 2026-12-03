//! Hashed `--config` file rendering under `${XDG_CACHE_HOME}/kiban/cfg/`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

use kiban_core::error::KibanError;
use kiban_core::plan::Plan;
use serde_json::{Map, Value, json};

use super::{AdapterId, has_explicit_override};
use crate::checks::lookup_override;

/// Returns `${XDG_CACHE_HOME:-$HOME/.cache}/kiban/cfg`.
#[must_use]
pub fn default_cfg_cache_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("kiban").join("cfg"))
}

/// Renders and caches the merged `--config` file for `adapter`.
///
/// Writes `<cache_dir>/<adapter>-<blake3>.<ext>` atomically so CLI and
/// `kiban lsp` always invoke the external tool with the exact same config file.
///
/// # Errors
///
/// Returns [`KibanError`] if serializing or writing the config file fails.
pub fn materialize_adapter_config(
    adapter: AdapterId,
    plan: &Plan,
    cache_dir: Option<&Path>,
) -> Result<Option<PathBuf>, KibanError> {
    let Some((ext, rendered)) = render_adapter_config(adapter, plan)? else {
        return Ok(None);
    };
    let dir = match cache_dir {
        Some(path) => path.to_path_buf(),
        None => match default_cfg_cache_dir() {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    fs::create_dir_all(&dir).map_err(|err| KibanError::io(&dir, err))?;

    let digest = blake3::hash(rendered.as_bytes()).to_hex().to_string();
    let short_hash = &digest[..16];
    let target = dir.join(format!("{}-{short_hash}.{ext}", adapter.as_str()));
    if target.is_file() {
        return Ok(Some(target));
    }

    let tmp = dir.join(format!(
        ".{}-{short_hash}.{ext}.tmp.{}",
        adapter.as_str(),
        process::id()
    ));
    fs::write(&tmp, rendered.as_bytes()).map_err(|err| KibanError::io(&tmp, err))?;
    fs::rename(&tmp, &target).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        KibanError::io(&target, err)
    })?;
    Ok(Some(target))
}

/// Extracts `files.extend-exclude` globs from the merged `typos` config.
#[must_use]
pub(super) fn typos_excludes(plan: &Plan) -> Vec<String> {
    let merged = merged_config(AdapterId::Typos, plan);
    merged
        .get("files")
        .and_then(|files| files.get("extend-exclude"))
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

/// Extracts `shfmt` CLI formatting flags from `configure "shfmt" { ... }`.
#[must_use]
pub(super) fn shfmt_args(plan: &Plan) -> Vec<String> {
    let merged = merged_config(AdapterId::Shfmt, plan);
    let mut args = Vec::new();
    if let Some(indent) = merged.get("indent").and_then(Value::as_u64) {
        args.push("-i".to_owned());
        args.push(indent.to_string());
    }
    if merged
        .get("binary_next_line")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        args.push("-bn".to_owned());
    }
    if merged
        .get("case_indent")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        args.push("-ci".to_owned());
    }
    if merged
        .get("space_redirects")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        args.push("-sr".to_owned());
    }
    if merged
        .get("simplify")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        args.push("-s".to_owned());
    }
    if let Some(dialect) = merged.get("language_dialect").and_then(Value::as_str) {
        args.push("-ln".to_owned());
        args.push(dialect.to_owned());
    }
    args
}

fn render_adapter_config(
    adapter: AdapterId,
    plan: &Plan,
) -> Result<Option<(&'static str, String)>, KibanError> {
    let merged = merged_config(adapter, plan);
    match adapter {
        AdapterId::Typos | AdapterId::Rumdl | AdapterId::Stylua => {
            let rendered = toml::to_string_pretty(&merged).map_err(|err| {
                KibanError::Eval(format!(
                    "failed to encode {} TOML config: {err}",
                    adapter.as_str()
                ))
            })?;
            Ok(Some(("toml", rendered)))
        }
        AdapterId::Hakkiri | AdapterId::Jactionlint => {
            if merged.as_object().is_none_or(Map::is_empty) && !has_explicit_override(plan, adapter)
            {
                return Ok(None);
            }
            Ok(Some(("yaml", encode_yaml(&merged))))
        }
        AdapterId::Shellcheck => {
            let text = encode_shellcheckrc(&merged);
            if text.is_empty() {
                Ok(None)
            } else {
                Ok(Some(("shellcheckrc", text)))
            }
        }
        AdapterId::Shfmt | AdapterId::Nixfmt => {
            let rendered = serde_json::to_string_pretty(&merged).map_err(|err| {
                KibanError::Eval(format!(
                    "failed to encode {} config: {err}",
                    adapter.as_str()
                ))
            })?;
            Ok(Some(("json", rendered)))
        }
    }
}

fn merged_config(adapter: AdapterId, plan: &Plan) -> Value {
    let mut base = default_pack_config(adapter);
    if let Some(override_val) = lookup_override(plan, adapter.as_str()) {
        merge_json(&mut base, override_val);
    }
    base
}

fn default_pack_config(adapter: AdapterId) -> Value {
    match adapter {
        AdapterId::Typos => json!({
            "files": {
                "extend-exclude": ["*.lock", "target/**"]
            }
        }),
        AdapterId::Rumdl => json!({
            "global": {
                "exclude": ["target/**", "CHANGELOG.md"],
                "disable": ["MD013"],
                "extend-enable": ["MD051", "MD052", "MD057"]
            }
        }),
        AdapterId::Hakkiri | AdapterId::Jactionlint | AdapterId::Shellcheck | AdapterId::Nixfmt => {
            json!({})
        }
        AdapterId::Shfmt => json!({
            "indent": 2,
            "case_indent": true
        }),
        AdapterId::Stylua => json!({
            "column_width": 100,
            "indent_type": "Spaces",
            "indent_width": 2
        }),
    }
}

fn merge_json(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (key, val) in src {
                if let Some(existing) = dst.get_mut(key) {
                    merge_json(existing, val);
                } else {
                    dst.insert(key.clone(), val.clone());
                }
            }
        }
        (dst, src) => *dst = src.clone(),
    }
}

fn encode_shellcheckrc(val: &Value) -> String {
    let Some(map) = val.as_object() else {
        return String::new();
    };
    let mut out = String::new();
    for (key, entry) in map {
        match entry {
            Value::String(text) => {
                let _ = writeln!(out, "{key}={text}");
            }
            Value::Bool(flag) => {
                let _ = writeln!(out, "{key}={flag}");
            }
            Value::Number(num) => {
                let _ = writeln!(out, "{key}={num}");
            }
            Value::Array(items) => {
                let joined: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                if !joined.is_empty() {
                    let _ = writeln!(out, "{key}={}", joined.join(","));
                }
            }
            Value::Null | Value::Object(_) => {}
        }
    }
    out
}

fn encode_yaml(val: &Value) -> String {
    let mut out = String::new();
    write_yaml_node(val, 0, &mut out);
    out
}

fn write_yaml_node(val: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match val {
        Value::Object(map) => {
            if map.is_empty() {
                let _ = writeln!(out, "{pad}{{}}");
                return;
            }
            for (key, entry) in map {
                let key_text = yaml_scalar(key);
                match entry {
                    Value::Object(nested) if nested.is_empty() => {
                        let _ = writeln!(out, "{pad}{key_text}: {{}}");
                    }
                    Value::Array(items) if items.is_empty() => {
                        let _ = writeln!(out, "{pad}{key_text}: []");
                    }
                    Value::Object(_) | Value::Array(_) => {
                        let _ = writeln!(out, "{pad}{key_text}:");
                        write_yaml_node(entry, indent + 2, out);
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                        let _ = writeln!(out, "{pad}{key_text}: {}", yaml_inline(entry));
                    }
                }
            }
        }
        Value::Array(items) => {
            for entry in items {
                match entry {
                    Value::Object(_) | Value::Array(_) => {
                        let _ = writeln!(out, "{pad}-");
                        write_yaml_node(entry, indent + 2, out);
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                        let _ = writeln!(out, "{pad}- {}", yaml_inline(entry));
                    }
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            let _ = writeln!(out, "{pad}{}", yaml_inline(val));
        }
    }
}

fn yaml_inline(val: &Value) -> String {
    match val {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(num) => num.to_string(),
        Value::String(text) => yaml_scalar(text),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(val).unwrap_or_default(),
    }
}

fn yaml_scalar(text: &str) -> String {
    let needs_quotes = text.is_empty()
        || text.contains([
            ':', '#', '\n', '\r', '"', '\'', '{', '}', '[', ']', ',', '*', '&', '!',
        ])
        || text.starts_with([' ', '-', '?'])
        || text.ends_with(' ');
    if needs_quotes {
        serde_json::to_string(text).unwrap_or_else(|_| format!(r#""{text}""#))
    } else {
        text.to_owned()
    }
}
