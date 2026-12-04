use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use std::{env, fs};

use kiban_core::error::KibanError;
use kiban_core::luau_api::{PHASE2_GLOBALS, phase2};
use mlua::{Error as LuaError, Lua, Table, Value};
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{Map, Number, Value as JsonValue};

use super::proc::{ChildOutput, run_argv};
use crate::sandbox::builders::{json_to_lua, lua_value_to_json, read_string_list};

pub(super) fn bind_phase2_globals(
    lua: &Lua,
    repo_root: &Path,
    callback_deadline: Instant,
    host_wait_nanos: &Arc<AtomicU64>,
) -> Result<(), KibanError> {
    let canonical_root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    bind_env(lua)?;
    bind_fs(lua, &canonical_root)?;
    bind_json(lua)?;
    bind_toml(lua)?;
    bind_yaml(lua)?;
    bind_proc(lua, &canonical_root, callback_deadline, host_wait_nanos)?;
    bind_git(lua, &canonical_root, callback_deadline, host_wait_nanos)?;
    bind_cargo(lua, &canonical_root, callback_deadline, host_wait_nanos)?;
    Ok(())
}

pub(super) fn strip_phase2_globals(lua: &Lua) -> Result<(), KibanError> {
    let globals = lua.globals();
    for global in PHASE2_GLOBALS {
        globals
            .set(global.name, Value::Nil)
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
    }
    Ok(())
}

fn bind_env(lua: &Lua) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    tbl.set(
        phase2::env::GET,
        lua.create_function(|_, key: String| Ok(env::var(key).ok()))
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::ENV, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_fs(lua: &Lua, canonical_root: &Path) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let root_read = canonical_root.to_path_buf();
    tbl.set(
        phase2::fs::READ,
        lua.create_function(move |_, rel: String| {
            let target = resolve_confined_path(&root_read, &rel)?;
            fs::read_to_string(&target)
                .map_err(|err| LuaError::RuntimeError(format!("{rel}: {err}")))
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let root_exists = canonical_root.to_path_buf();
    tbl.set(
        phase2::fs::EXISTS,
        lua.create_function(move |_, rel: String| {
            Ok(resolve_confined_path(&root_exists, &rel).is_ok_and(|target| target.exists()))
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    lua.globals()
        .set(phase2::FS, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_json(lua: &Lua) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    tbl.set(
        phase2::json::PARSE,
        lua.create_function(|lua, text: String| {
            let parsed: JsonValue = serde_json::from_str(&text)
                .map_err(|err| LuaError::RuntimeError(format!("invalid JSON: {err}")))?;
            json_to_lua(lua, &parsed)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    tbl.set(
        phase2::json::STRINGIFY,
        lua.create_function(|_, val: Value| {
            let mut visited = BTreeSet::new();
            let json = lua_value_to_json(val, 0, &mut visited)?;
            serde_json::to_string(&json)
                .map_err(|err| LuaError::RuntimeError(format!("JSON encode failed: {err}")))
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    lua.globals()
        .set(phase2::JSON, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_toml(lua: &Lua) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    tbl.set(
        phase2::toml::PARSE,
        lua.create_function(|lua, text: String| {
            let parsed: JsonValue = toml::from_str(&text)
                .map_err(|err| LuaError::RuntimeError(format!("invalid TOML: {err}")))?;
            json_to_lua(lua, &parsed)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::TOML, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_yaml(lua: &Lua) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    tbl.set(
        phase2::yaml::PARSE,
        lua.create_function(|lua, text: String| {
            let docs = Yaml::load_from_str(&text)
                .map_err(|err| LuaError::RuntimeError(format!("invalid YAML: {err}")))?;
            let Some(doc) = docs.first() else {
                return Ok(Value::Nil);
            };
            let json = yaml_to_json(doc)?;
            json_to_lua(lua, &json)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::YAML, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_proc(
    lua: &Lua,
    canonical_root: &Path,
    callback_deadline: Instant,
    host_wait_nanos: &Arc<AtomicU64>,
) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let cwd = canonical_root.to_path_buf();
    let wait_nanos = Arc::clone(host_wait_nanos);
    tbl.set(
        phase2::proc::RUN,
        lua.create_function(move |lua, argv_tbl: Table| {
            let argv = read_string_list(&argv_tbl)?;
            let output = run_timed_subprocess(&argv, &cwd, callback_deadline, &wait_nanos)?;
            child_output_to_table(lua, &output)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::PROC, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_git(
    lua: &Lua,
    canonical_root: &Path,
    callback_deadline: Instant,
    host_wait_nanos: &Arc<AtomicU64>,
) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let cwd = canonical_root.to_path_buf();
    let wait_nanos = Arc::clone(host_wait_nanos);
    tbl.set(
        phase2::git::RUN,
        lua.create_function(move |lua, args_tbl: Table| {
            let mut argv = vec!["git".to_owned()];
            argv.extend(read_string_list(&args_tbl)?);
            let output = run_timed_subprocess(&argv, &cwd, callback_deadline, &wait_nanos)?;
            child_output_to_table(lua, &output)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::GIT, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_cargo(
    lua: &Lua,
    canonical_root: &Path,
    callback_deadline: Instant,
    host_wait_nanos: &Arc<AtomicU64>,
) -> Result<(), KibanError> {
    let tbl = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let cwd = canonical_root.to_path_buf();
    let wait_nanos = Arc::clone(host_wait_nanos);
    tbl.set(
        phase2::cargo::RUN,
        lua.create_function(move |lua, args_tbl: Table| {
            let mut argv = vec!["cargo".to_owned()];
            argv.extend(read_string_list(&args_tbl)?);
            let output = run_timed_subprocess(&argv, &cwd, callback_deadline, &wait_nanos)?;
            child_output_to_table(lua, &output)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    lua.globals()
        .set(phase2::CARGO, tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn run_timed_subprocess(
    argv: &[String],
    cwd: &Path,
    callback_deadline: Instant,
    host_wait_nanos: &AtomicU64,
) -> mlua::Result<ChildOutput> {
    let started = Instant::now();
    let remaining = callback_deadline.saturating_duration_since(started);
    if remaining.is_zero() {
        return Err(LuaError::RuntimeError(
            "Phase 2 wall-time budget exceeded before subprocess start".to_owned(),
        ));
    }
    let result = run_argv(argv, cwd, remaining);
    let elapsed_nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    host_wait_nanos.fetch_add(elapsed_nanos, Ordering::Relaxed);
    result.map_err(|err| LuaError::RuntimeError(err.to_string()))
}

fn child_output_to_table(lua: &Lua, output: &ChildOutput) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(0, 4)?;
    tbl.set(phase2::proc_result::OK, output.ok)?;
    tbl.set(phase2::proc_result::CODE, output.code)?;
    tbl.set(phase2::proc_result::STDOUT, output.stdout.as_str())?;
    tbl.set(phase2::proc_result::STDERR, output.stderr.as_str())?;
    Ok(tbl)
}

fn resolve_confined_path(canonical_root: &Path, rel: &str) -> mlua::Result<PathBuf> {
    let candidate = Path::new(rel);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(LuaError::RuntimeError(format!(
            "path {rel:?} must stay inside repository root"
        )));
    }
    let joined = canonical_root.join(candidate);
    let canonical = joined
        .canonicalize()
        .map_err(|err| LuaError::RuntimeError(format!("{rel}: {err}")))?;
    if !canonical.starts_with(canonical_root) {
        return Err(LuaError::RuntimeError(format!(
            "path {rel:?} escapes repository root"
        )));
    }
    Ok(canonical)
}

fn yaml_to_json(node: &Yaml<'_>) -> mlua::Result<JsonValue> {
    match node {
        Yaml::Value(scalar) => scalar_to_json(scalar),
        Yaml::Representation(raw, _, _) => Ok(JsonValue::String(raw.as_ref().to_owned())),
        Yaml::Sequence(items) => {
            let mut arr = Vec::with_capacity(items.len());
            for item in items {
                arr.push(yaml_to_json(item)?);
            }
            Ok(JsonValue::Array(arr))
        }
        Yaml::Mapping(entries) => {
            let mut map = Map::with_capacity(entries.len());
            for (k, v) in entries {
                let key = match k {
                    Yaml::Value(Scalar::String(s)) => s.as_ref().to_owned(),
                    Yaml::Value(Scalar::Integer(n)) => n.to_string(),
                    Yaml::Value(Scalar::Boolean(b)) => b.to_string(),
                    Yaml::Representation(raw, _, _) => raw.as_ref().to_owned(),
                    Yaml::Value(Scalar::Null | Scalar::FloatingPoint(_))
                    | Yaml::Sequence(_)
                    | Yaml::Mapping(_)
                    | Yaml::Tagged(_, _)
                    | Yaml::Alias(_)
                    | Yaml::BadValue => {
                        return Err(LuaError::RuntimeError(
                            "unsupported non-string YAML mapping key".to_owned(),
                        ));
                    }
                };
                map.insert(key, yaml_to_json(v)?);
            }
            Ok(JsonValue::Object(map))
        }
        Yaml::Tagged(_, inner) => yaml_to_json(inner),
        Yaml::Alias(_) | Yaml::BadValue => Err(LuaError::RuntimeError(
            "unsupported YAML alias or invalid node".to_owned(),
        )),
    }
}

fn scalar_to_json(scalar: &Scalar<'_>) -> mlua::Result<JsonValue> {
    match scalar {
        Scalar::Null => Ok(JsonValue::Null),
        Scalar::Boolean(flag) => Ok(JsonValue::Bool(*flag)),
        Scalar::Integer(n) => Ok(JsonValue::Number((*n).into())),
        Scalar::FloatingPoint(f) => Number::from_f64(f.into_inner())
            .map(JsonValue::Number)
            .ok_or_else(|| LuaError::RuntimeError("non-finite float in YAML".to_owned())),
        Scalar::String(s) => Ok(JsonValue::String(s.as_ref().to_owned())),
    }
}
