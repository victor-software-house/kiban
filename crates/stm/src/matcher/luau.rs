//! Sandboxed Luau hooks for match checks and edits.

use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

use kiban_core::error::KibanError;
use mlua::{Error as LuaError, Function, Lua, Table, Value, VmState};

use super::{CaptureSpan, MatchResult};

const LUAU_SANDBOX_MEMORY_LIMIT_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn filter_matches_with_luau(
    matches: Vec<MatchResult>,
    predicate: &str,
    timeout_ms: u64,
) -> Result<Vec<MatchResult>, KibanError> {
    let (lua, deadline) = new_pure_sandbox(timeout_ms)?;
    let func = compile_luau_chunk(&lua, predicate, "@stm_where")?;
    let mut kept = Vec::with_capacity(matches.len());
    for matched in matches {
        let env = new_match_env(&lua, &matched.captures)?;
        func.set_environment(env)
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
        deadline.set(Instant::now());
        let val: Value = func
            .call(())
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
        if is_truthy(&val) {
            kept.push(matched);
        }
    }
    Ok(kept)
}

/// Runs a sandboxed Luau check with `captures` in scope.
///
/// # Errors
///
/// Fails on syntax errors, blocked I/O, memory caps, or timeouts.
pub fn eval_luau_predicate(
    luau_expr: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    timeout_ms: u64,
) -> Result<bool, KibanError> {
    let (lua, deadline) = new_pure_sandbox(timeout_ms)?;
    let func = compile_luau_chunk(&lua, luau_expr, "@stm_where")?;
    let env = new_match_env(&lua, captures)?;
    func.set_environment(env)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    deadline.set(Instant::now());
    let val: Value = func
        .call(())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    Ok(is_truthy(&val))
}

/// Runs a sandboxed Luau edit hook and returns replacement text.
///
/// # Errors
///
/// Fails on runtime errors, timeouts, or a non-string result.
pub fn eval_luau_transform(
    luau_body: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    timeout_ms: u64,
) -> Result<String, KibanError> {
    let (lua, deadline) = new_pure_sandbox(timeout_ms)?;
    let func = compile_luau_chunk(&lua, luau_body, "@stm_transform")?;
    let env = new_match_env(&lua, captures)?;
    func.set_environment(env)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    deadline.set(Instant::now());
    let val: Value = func
        .call(())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    match val {
        Value::String(s) => s
            .to_str()
            .map(|borrowed| borrowed.to_owned())
            .map_err(|err| KibanError::luau(None, err.to_string())),
        other @ (Value::Nil
        | Value::Boolean(_)
        | Value::LightUserData(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::Vector(_)
        | Value::Table(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(_)) => Err(KibanError::luau(
            None,
            format!(
                "stm transform must return a string, got {}",
                other.type_name()
            ),
        )),
    }
}

fn compile_luau_chunk(lua: &Lua, body: &str, name: &str) -> Result<Function, KibanError> {
    let trimmed = body.trim();
    if let Ok(expr_fn) = lua
        .load(format!("return ({trimmed})"))
        .set_name(name)
        .into_function()
    {
        return Ok(expr_fn);
    }
    lua.load(trimmed)
        .set_name(name)
        .into_function()
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

const fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Boolean(flag) => *flag,
        Value::Nil => false,
        Value::LightUserData(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::Vector(_)
        | Value::String(_)
        | Value::Table(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(_) => true,
    }
}

fn new_pure_sandbox(timeout_ms: u64) -> Result<(Lua, Rc<Cell<Instant>>), KibanError> {
    let lua = Lua::new();
    let _ = lua
        .set_memory_limit(LUAU_SANDBOX_MEMORY_LIMIT_BYTES)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let globals = lua.globals();
    for blocked in [
        "os",
        "io",
        "dofile",
        "loadfile",
        "collectgarbage",
        "require",
    ] {
        globals
            .set(blocked, Value::Nil)
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
    }
    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let limit = Duration::from_millis(timeout_ms.max(1));
    let start = Rc::new(Cell::new(Instant::now()));
    let timer = Rc::clone(&start);
    lua.set_interrupt(move |_| {
        if timer.get().elapsed() > limit {
            Err(LuaError::external(KibanError::operation(
                "stm Luau hook",
                format!("CPU timeout exceeded ({timeout_ms} ms)"),
            )))
        } else {
            Ok(VmState::Continue)
        }
    });
    Ok((lua, start))
}

fn new_match_env(lua: &Lua, captures: &BTreeMap<String, CaptureSpan>) -> Result<Table, KibanError> {
    let env = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let mt = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    mt.set("__index", lua.globals())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    mt.set("__metatable", false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    env.set_metatable(Some(mt))
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let tbl = build_captures_table(lua, captures)?;
    env.set("captures", tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    Ok(env)
}

fn build_captures_table(
    lua: &Lua,
    captures: &BTreeMap<String, CaptureSpan>,
) -> Result<Table, KibanError> {
    let tbl: Table = lua
        .create_table_with_capacity(0, captures.len())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    for (name, span) in captures {
        if span.is_variadic {
            let seq = lua
                .create_table_with_capacity(span.elements.len(), 0)
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
            for (idx, element) in span.elements.iter().enumerate() {
                seq.set(idx + 1, element.as_str())
                    .map_err(|err| KibanError::luau(None, err.to_string()))?;
            }
            tbl.set(name.as_str(), seq)
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
        } else {
            tbl.set(name.as_str(), span.text.as_str())
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
        }
    }
    Ok(tbl)
}
