//! Luau and JSON value helpers for config builders.

use std::collections::BTreeSet;

use kiban_core::error::KibanError;
use mlua::{Error as LuaError, Integer, Lua, Table, Value};
use serde_json::{Map, Number, Value as JsonValue};

const MAX_CONFIG_DEPTH: usize = 64;

pub(crate) fn read_luau_string_list(tbl: &Table) -> mlua::Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in tbl.sequence_values::<String>() {
        out.push(entry?);
    }
    Ok(out)
}

pub(in crate::sandbox) fn read_string_or_list(tbl: &Table, key: &str) -> mlua::Result<Vec<String>> {
    match tbl.get::<Value>(key)? {
        Value::Nil => Ok(Vec::new()),
        Value::String(s) => Ok(vec![s.to_str()?.to_owned()]),
        Value::Table(list) => read_luau_string_list(&list),
        other @ (Value::Boolean(_)
        | Value::LightUserData(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::Vector(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(..)) => Err(LuaError::external(KibanError::invalid_setting(
            key,
            other.type_name(),
            "string or list of strings",
        ))),
    }
}

pub(crate) fn lua_value_to_json(
    val: Value,
    depth: usize,
    visited: &mut BTreeSet<usize>,
) -> mlua::Result<JsonValue> {
    match val {
        Value::Nil => Ok(JsonValue::Null),
        Value::Boolean(b) => Ok(JsonValue::Bool(b)),
        Value::Integer(n) => Ok(JsonValue::Number(n.into())),
        Value::Number(n) => Number::from_f64(n)
            .map(JsonValue::Number)
            .ok_or_else(|| LuaError::RuntimeError("non-finite number in config".to_owned())),
        Value::String(s) => Ok(JsonValue::String(s.to_str()?.to_owned())),
        Value::Table(tbl) => lua_table_to_json(&tbl, depth + 1, visited),
        other @ (Value::LightUserData(_)
        | Value::Vector(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(..)) => Err(LuaError::external(KibanError::invalid_setting(
            "config value type",
            other.type_name(),
            "nil, boolean, number, string, or table",
        ))),
    }
}

pub(crate) fn json_to_lua(lua: &Lua, value: &JsonValue) -> mlua::Result<Value> {
    match value {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(flag) => Ok(Value::Boolean(*flag)),
        JsonValue::Number(num) => {
            if let Some(int_val) = num.as_i64()
                && let Ok(lua_int) = Integer::try_from(int_val)
            {
                return Ok(Value::Integer(lua_int));
            }
            num.as_f64()
                .map(Value::Number)
                .ok_or_else(|| LuaError::RuntimeError("number out of range for Luau".to_owned()))
        }
        JsonValue::String(text) => Ok(Value::String(lua.create_string(text)?)),
        JsonValue::Array(items) => {
            let tbl = lua.create_table_with_capacity(items.len(), 0)?;
            for (idx, item) in items.iter().enumerate() {
                tbl.set(idx + 1, json_to_lua(lua, item)?)?;
            }
            Ok(Value::Table(tbl))
        }
        JsonValue::Object(entries) => {
            let tbl = lua.create_table_with_capacity(0, entries.len())?;
            for (key, entry) in entries {
                tbl.set(key.as_str(), json_to_lua(lua, entry)?)?;
            }
            Ok(Value::Table(tbl))
        }
    }
}

pub(in crate::sandbox) fn lua_table_to_json(
    tbl: &Table,
    depth: usize,
    visited: &mut BTreeSet<usize>,
) -> mlua::Result<JsonValue> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(LuaError::external(KibanError::out_of_range(
            "config table nesting depth",
            depth,
            format!("at most {MAX_CONFIG_DEPTH}"),
        )));
    }
    let ptr = tbl.to_pointer().addr();
    visited
        .insert(ptr)
        .then(|| {
            let converted = convert_table_entries(tbl, depth, visited);
            visited.remove(&ptr);
            converted
        })
        .ok_or_else(|| LuaError::RuntimeError("cyclic table in config".to_owned()))?
}

fn convert_table_entries(
    tbl: &Table,
    depth: usize,
    visited: &mut BTreeSet<usize>,
) -> mlua::Result<JsonValue> {
    let len = tbl.raw_len();
    let mut pairs_count = 0usize;
    let mut is_seq = true;
    for pair in tbl.pairs::<Value, Value>() {
        let (k, _) = pair?;
        pairs_count += 1;
        if !matches!(k, Value::Integer(idx) if idx >= 1 && usize::try_from(idx).ok() == Some(pairs_count))
        {
            is_seq = false;
        }
    }
    if is_seq && pairs_count == len && len > 0 {
        let mut arr = Vec::with_capacity(len);
        for item in tbl.sequence_values::<Value>() {
            arr.push(lua_value_to_json(item?, depth, visited)?);
        }
        return Ok(JsonValue::Array(arr));
    }

    let mut map = Map::new();
    for pair in tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        map.insert(k, lua_value_to_json(v, depth, visited)?);
    }
    Ok(JsonValue::Object(map))
}
