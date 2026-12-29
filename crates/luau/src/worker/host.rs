use std::{
    collections::BTreeSet,
    env, fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use kiban_core::{
    error::KibanError,
    luau_api::{
        PHASE2_GLOBALS,
        phase2::{
            self, cargo, env as env_api, fs as fs_api, git, json, proc, proc_result,
            toml as toml_api, yaml,
        },
    },
    yaml::parse_yaml_to_json_strict,
};
use mlua::{Error as LuaError, Lua, Table, Value};
use serde_json::Value as JsonValue;

use super::proc::{ChildOutput, run_argv};
use crate::sandbox::builders::{json_to_lua, lua_value_to_json, read_luau_string_list};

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
        env_api::GET,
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
        fs_api::READ,
        lua.create_function(move |_, rel: String| {
            let target = resolve_confined_path(&root_read, &rel)?;
            fs::read_to_string(&target)
                .map_err(|err| LuaError::external(KibanError::io(rel.as_str(), err)))
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let root_exists = canonical_root.to_path_buf();
    tbl.set(
        fs_api::EXISTS,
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
        json::PARSE,
        lua.create_function(|lua, text: String| {
            let parsed: JsonValue = serde_json::from_str(&text)
                .map_err(|err| LuaError::external(KibanError::parse("JSON", err)))?;
            json_to_lua(lua, &parsed)
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?,
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;

    tbl.set(
        json::STRINGIFY,
        lua.create_function(|_, val: Value| {
            let mut visited = BTreeSet::new();
            let json = lua_value_to_json(val, 0, &mut visited)?;
            serde_json::to_string(&json)
                .map_err(|err| LuaError::external(KibanError::serialization("JSON", err)))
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
        toml_api::PARSE,
        lua.create_function(|lua, text: String| {
            let parsed: JsonValue = toml::from_str(&text)
                .map_err(|err| LuaError::external(KibanError::parse("TOML", err)))?;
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
        yaml::PARSE,
        lua.create_function(|lua, text: String| {
            let json = parse_yaml_to_json_strict(&text)
                .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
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
        proc::RUN,
        lua.create_function(move |lua, argv_tbl: Table| {
            let argv = read_luau_string_list(&argv_tbl)?;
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
        git::RUN,
        lua.create_function(move |lua, args_tbl: Table| {
            let mut argv = vec!["git".to_owned()];
            argv.extend(read_luau_string_list(&args_tbl)?);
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
        cargo::RUN,
        lua.create_function(move |lua, args_tbl: Table| {
            let mut argv = vec!["cargo".to_owned()];
            argv.extend(read_luau_string_list(&args_tbl)?);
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
    tbl.set(proc_result::OK, output.ok)?;
    tbl.set(proc_result::CODE, output.code)?;
    tbl.set(proc_result::STDOUT, output.stdout.as_str())?;
    tbl.set(proc_result::STDERR, output.stderr.as_str())?;
    Ok(tbl)
}

fn resolve_confined_path(canonical_root: &Path, rel: &str) -> mlua::Result<PathBuf> {
    let candidate = Path::new(rel);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(LuaError::external(KibanError::invalid_setting(
            "path",
            rel,
            "a relative path inside repository root",
        )));
    }
    let canonical = canonical_root
        .join(candidate)
        .canonicalize()
        .map_err(|err| LuaError::external(KibanError::io(rel, err)))?;
    canonical
        .starts_with(canonical_root)
        .then_some(canonical)
        .ok_or_else(|| {
            LuaError::external(KibanError::invalid_setting(
                "path",
                rel,
                "a path inside repository root",
            ))
        })
}
