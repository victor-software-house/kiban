//! Hashed `--config` file rendering under `${XDG_CACHE_HOME}/kiban/cfg/`.

#[cfg(test)]
mod tests;

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process,
};

use bok::Defaults;
use kiban_core::{cache::xdg_cache_dir, error::KibanError, plan::Plan};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::{AdapterId, has_explicit_override};
use crate::checks::lookup_override;

/// Returns `${XDG_CACHE_HOME:-$HOME/.cache}/kiban/cfg`.
#[must_use]
pub fn default_cfg_cache_dir() -> Option<PathBuf> {
    Some(xdg_cache_dir()?.join("kiban").join("cfg"))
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
    let Some(((ext, rendered), dir)) = render_adapter_config(adapter, plan)?.and_then(|rendered| {
        cache_dir
            .map(Path::to_path_buf)
            .or_else(default_cfg_cache_dir)
            .map(|dir| (rendered, dir))
    }) else {
        return Ok(None);
    };
    fs::create_dir_all(&dir).map_err(|err| KibanError::io(&dir, err))?;

    let digest = blake3::hash(rendered.as_bytes()).to_hex();
    let short_hash = digest.as_str().get(..16).unwrap_or(digest.as_str());
    let target = dir.join(format!("{}-{short_hash}.{ext}", adapter.as_str()));
    if !target.is_file() {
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
    }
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

fn deserialize_opt_or_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(raw).ok())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ShfmtConfig {
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    indent: Option<u64>,
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    binary_next_line: Option<bool>,
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    case_indent: Option<bool>,
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    space_redirects: Option<bool>,
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    simplify: Option<bool>,
    #[serde(deserialize_with = "deserialize_opt_or_none")]
    language_dialect: Option<String>,
}

impl ShfmtConfig {
    fn from_defaults() -> Self {
        let defaults = ShfmtDefaults::default();
        Self {
            indent: Some(defaults.indent),
            case_indent: Some(defaults.case_indent),
            ..Self::default()
        }
    }

    fn apply_layer(&mut self, layer: Self) {
        let Self {
            indent,
            binary_next_line,
            case_indent,
            space_redirects,
            simplify,
            language_dialect,
        } = layer;
        self.indent = indent.or(self.indent);
        self.binary_next_line = binary_next_line.or(self.binary_next_line);
        self.case_indent = case_indent.or(self.case_indent);
        self.space_redirects = space_redirects.or(self.space_redirects);
        self.simplify = simplify.or(self.simplify);
        self.language_dialect = language_dialect.or_else(|| self.language_dialect.take());
    }
}

/// Extracts `shfmt` CLI formatting flags from `configure "shfmt" { ... }`.
#[must_use]
pub(super) fn shfmt_args(plan: &Plan) -> Vec<String> {
    let mut cfg = ShfmtConfig::from_defaults();
    for key in AdapterId::Shfmt.config_keys().iter().rev() {
        if let Some(override_val) = lookup_override(plan, key)
            && let Ok(layer) = serde_json::from_value::<ShfmtConfig>(override_val.clone())
        {
            cfg.apply_layer(layer);
        }
    }
    let mut args = Vec::new();
    if let Some(indent) = cfg.indent {
        args.extend(["-i".to_owned(), indent.to_string()]);
    }
    let flags = [
        (cfg.binary_next_line, "-bn"),
        (cfg.case_indent, "-ci"),
        (cfg.space_redirects, "-sr"),
        (cfg.simplify, "-s"),
    ];
    args.extend(
        flags
            .into_iter()
            .filter(|&(enabled, _)| enabled == Some(true))
            .map(|(_, flag)| flag.to_owned()),
    );
    if let Some(dialect) = cfg.language_dialect {
        args.extend(["-ln".to_owned(), dialect]);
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
                KibanError::serialization(format!("{} TOML config", adapter.as_str()), err)
            })?;
            Ok(Some(("toml", rendered)))
        }
        AdapterId::Hakkiri | AdapterId::Arbitre => {
            if merged.as_object().is_none_or(Map::is_empty) && !has_explicit_override(plan, adapter)
            {
                return Ok(None);
            }
            Ok(Some(("yaml", encode_yaml(&merged))))
        }
        AdapterId::Shellcheck => {
            let text = encode_shellcheckrc(&merged);
            if text.is_empty() { Ok(None) } else { Ok(Some(("shellcheckrc", text))) }
        }
        AdapterId::Shfmt | AdapterId::Nixfmt => {
            let rendered = serde_json::to_string_pretty(&merged).map_err(|err| {
                KibanError::serialization(format!("{} config", adapter.as_str()), err)
            })?;
            Ok(Some(("json", rendered)))
        }
    }
}

fn merged_config(adapter: AdapterId, plan: &Plan) -> Value {
    let mut base = default_pack_config(adapter);
    for key in adapter.config_keys().iter().rev() {
        if let Some(override_val) = lookup_override(plan, key) {
            merge_json(&mut base, override_val);
        }
    }
    base
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "typos.files")]
struct TyposFilesDefaults {
    #[serde(rename = "extend-exclude")]
    #[bok(key = "extend-exclude")]
    extend_exclude: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "typos")]
struct TyposDefaults {
    #[bok(nested)]
    files: TyposFilesDefaults,
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "rumdl.global")]
struct RumdlGlobalDefaults {
    exclude: &'static [&'static str],
    disable: &'static [&'static str],
    #[serde(rename = "extend-enable")]
    #[bok(key = "extend-enable")]
    extend_enable: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "rumdl")]
struct RumdlDefaults {
    #[bok(nested)]
    global: RumdlGlobalDefaults,
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "shfmt")]
struct ShfmtDefaults {
    indent: u64,
    case_indent: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Defaults)]
#[bok(file = "src/assets/adapter_defaults.toml", section = "stylua")]
struct StyluaDefaults {
    column_width: u16,
    #[serde(rename = "indent_type")]
    #[bok(key = "indent_type")]
    indent_style: &'static str,
    indent_width: u8,
}

fn serialize_defaults<T: Serialize>(value: T) -> Value {
    serde_json::to_value(value).unwrap_or_else(|_| Value::Object(Map::new()))
}

fn default_pack_config(adapter: AdapterId) -> Value {
    match adapter {
        AdapterId::Typos => serialize_defaults(TyposDefaults::default()),
        AdapterId::Rumdl => serialize_defaults(RumdlDefaults::default()),
        AdapterId::Hakkiri | AdapterId::Arbitre | AdapterId::Shellcheck | AdapterId::Nixfmt => {
            Value::Object(Map::new())
        }
        AdapterId::Shfmt => serialize_defaults(ShfmtDefaults::default()),
        AdapterId::Stylua => serialize_defaults(StyluaDefaults::default()),
    }
}

fn merge_json(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (key, val) in src {
                dst.entry(key.clone())
                    .and_modify(|existing| merge_json(existing, val))
                    .or_insert_with(|| val.clone());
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
