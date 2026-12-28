//! Phase 1 Luau builders for `ignore`, `sanity`, and legacy `exclude`
//! rejection.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use kiban_core::{
    error::KibanError,
    luau_api::phase1::{self, ignore, rule, sanity},
    plan::{
        AuditLevel, GrammarsConfig, IgnoreConfig, IgnoreEntry, ImportsOverride,
        validate_metadata_key, validate_nested_filename,
    },
};
use mlua::{Error as LuaError, Lua, Table, Value};
use serde_json::Value as JsonValue;

use super::{
    artifacts_builder::bind_artifacts,
    builders::{lua_table_to_json, read_luau_string_list, read_string_or_list},
};
use crate::sandbox::PlanBuilder;

pub(super) fn bind_policy_builders(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
) -> Result<(), KibanError> {
    bind_ignore(lua, state)?;
    bind_legacy_exclude_rejection(lua)?;
    bind_sanity(lua, state)?;
    bind_artifacts(lua, state)?;
    bind_organize_imports(lua, state)?;
    bind_grammars(lua, state)?;
    Ok(())
}

fn parse_ignore_entry(val: Value) -> mlua::Result<IgnoreEntry> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "mlua::Value has many non-string/table variants rejected uniformly"
    )]
    match val {
        Value::String(raw) => Ok(IgnoreEntry {
            paths: vec![raw.to_str()?.to_owned()],
            reason: None,
            task: None,
            on_unused: None,
        }),
        Value::Table(item) => {
            let paths = read_string_or_list(&item, ignore::PATHS)?;
            if paths.is_empty() {
                return Err(LuaError::RuntimeError(
                    "ignore table entry must set non-empty `paths`".to_owned(),
                ));
            }
            let reason = item.get::<Option<String>>(ignore::REASON)?;
            let task = item.get::<Option<String>>(ignore::TASK)?;
            let on_unused = parse_optional_audit_level(&item, ignore::ON_UNUSED)?;
            Ok(IgnoreEntry {
                paths,
                reason,
                task,
                on_unused,
            })
        }
        other => Err(LuaError::external(KibanError::invalid_setting(
            "ignore entry",
            other.type_name(),
            "string or table",
        ))),
    }
}

fn parse_optional_audit_level(tbl: &Table, key: &str) -> mlua::Result<Option<AuditLevel>> {
    tbl.get::<Option<String>>(key)?
        .map(|raw| AuditLevel::parse(&raw).map_err(|err| LuaError::RuntimeError(err.to_string())))
        .transpose()
}

fn parse_nested_ignore_options(tbl: &Table, builder: &mut PlanBuilder) -> mlua::Result<()> {
    if let Some(level) = parse_optional_audit_level(tbl, ignore::ON_UNUSED_IGNORE)? {
        builder.audit.unused_ignore = Some(level);
    }
    if let Some(level) = parse_optional_audit_level(tbl, ignore::ON_MISSING_REASON)? {
        builder.audit.missing_ignore_reason = Some(level);
    }
    if let Some(enabled) = tbl.get::<Option<bool>>(ignore::NESTED_ENABLED)? {
        builder.plan.ignore.nested_enabled = enabled;
    }
    if let Some(filename) = tbl.get::<Option<String>>(ignore::NESTED_FILENAME)? {
        validate_nested_filename(&filename)
            .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
        builder.plan.ignore.nested_filename = filename;
    }
    if let Some(depth) = tbl.get::<Option<i64>>(ignore::MAX_NESTED_DEPTH)? {
        let parsed = usize::try_from(depth).map_err(|_err| {
            LuaError::external(KibanError::out_of_range(
                "ignore.max_nested_depth",
                depth,
                "must be a non-negative integer",
            ))
        })?;
        builder.plan.ignore.max_nested_depth = Some(parsed);
    }
    if let Some(level) = parse_optional_audit_level(tbl, ignore::NESTED_ON_UNUSED)? {
        builder.plan.ignore.nested_on_unused = Some(level);
    }
    if let Some(level) = parse_optional_audit_level(tbl, ignore::NESTED_ON_MISSING_REASON)? {
        builder.plan.ignore.nested_on_missing_reason = Some(level);
    }
    if let Some(keys_tbl) = tbl.get::<Option<Table>>(ignore::NESTED_METADATA_KEYS)? {
        let raw_keys = read_luau_string_list(&keys_tbl)?;
        let validated = raw_keys
            .iter()
            .map(|raw| validate_metadata_key(raw))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
        if validated.is_empty() {
            return Err(LuaError::RuntimeError(
                "ignore.nested_metadata_keys must not be empty".to_owned(),
            ));
        }
        builder.plan.ignore.nested_metadata_keys = validated;
    }
    Ok(())
}

fn bind_ignore(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::IGNORE,
            lua.create_function(move |_, tbl: Table| {
                let mut entries = Vec::new();
                for pair in tbl.sequence_values::<Value>() {
                    entries.push(parse_ignore_entry(pair?)?);
                }
                let mut builder = st.borrow_mut();
                parse_nested_ignore_options(&tbl, &mut builder)?;
                builder.plan.ignore.entries.extend(entries);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_legacy_exclude_rejection(lua: &Lua) -> Result<(), KibanError> {
    lua.globals()
        .set(
            "exclude",
            lua.create_function(|_, _arg: Value| -> mlua::Result<()> {
                Err(LuaError::RuntimeError(
                    "`exclude` is removed; migrate to ordered `ignore { ... }` with `!` negation and optional `reason`/`task`/`on_unused`"
                        .to_owned(),
                ))
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_sanity(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::SANITY,
            lua.create_function(move |_, tbl: Table| {
                let mut builder = st.borrow_mut();
                if let Some(val) = tbl.get::<Option<i64>>(sanity::MAX_PER_RULE_PER_FILE)? {
                    builder.plan.sanity.max_per_rule_per_file = usize::try_from(val)
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| {
                            LuaError::RuntimeError(
                                "sanity.max_per_rule_per_file must be a positive integer"
                                    .to_owned(),
                            )
                        })?;
                }
                if let Some(val) = tbl.get::<Option<i64>>(sanity::MAX_TOTAL_PER_FILE)? {
                    builder.plan.sanity.max_total_per_file = usize::try_from(val)
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| {
                            LuaError::RuntimeError(
                                "sanity.max_total_per_file must be a positive integer".to_owned(),
                            )
                        })?;
                }
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_organize_imports(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::ORGANIZE_IMPORTS,
            lua.create_function(move |_, tbl: Table| {
                let mut visited = BTreeSet::new();
                let json = lua_table_to_json(&tbl, 0, &mut visited)?;
                let parsed = ImportsOverride::from_flat_organize_json(&json)
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                // Validate eagerly so bad confidence or rank weights fail in
                // Phase 1.
                let _ = parsed
                    .resolve()
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                st.borrow_mut()
                    .plan
                    .imports
                    .get_or_insert_with(ImportsOverride::default)
                    .merge_from(&parsed);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_grammars(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::GRAMMARS,
            lua.create_function(move |_, tbl: Table| {
                let mut visited = BTreeSet::new();
                let json = lua_table_to_json(&tbl, 0, &mut visited)?;
                let parsed = GrammarsConfig::from_json_override(&json)
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                st.borrow_mut().plan.grammars.merge_from(parsed);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

pub(super) fn read_rule_allow_list(tbl: &Table) -> mlua::Result<Vec<String>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "mlua::Value has many non-string/table variants rejected uniformly"
    )]
    match tbl.get::<Value>(rule::ALLOW)? {
        Value::Nil => Ok(Vec::new()),
        Value::String(raw) => Ok(vec![raw.to_str()?.to_owned()]),
        Value::Table(list) => read_luau_string_list(&list),
        other => Err(LuaError::external(KibanError::invalid_setting(
            "rule.allow",
            other.type_name(),
            "string or list of strings",
        ))),
    }
}

pub(super) fn apply_configure_ignore_override(
    cfg: &mut IgnoreConfig,
    val: &JsonValue,
) -> Result<(), KibanError> {
    const KNOWN_IGNORE_KEYS: &[&str] = &[
        ignore::NESTED_ENABLED,
        ignore::NESTED_FILENAME,
        ignore::MAX_NESTED_DEPTH,
        ignore::ON_UNUSED_IGNORE,
        ignore::ON_MISSING_REASON,
        ignore::NESTED_ON_UNUSED,
        ignore::NESTED_ON_MISSING_REASON,
        ignore::NESTED_METADATA_KEYS,
    ];
    let Some(map) = val.as_object() else {
        return Err(KibanError::invalid_option(
            "ignore",
            "config",
            "expected a table",
        ));
    };
    if let Some(unknown) = map
        .keys()
        .find(|k| !KNOWN_IGNORE_KEYS.contains(&k.as_str()))
    {
        return Err(KibanError::invalid_option(
            "ignore",
            unknown,
            "unknown field",
        ));
    }
    if let Some(flag) = map.get(ignore::NESTED_ENABLED) {
        cfg.nested_enabled = flag.as_bool().ok_or_else(|| {
            KibanError::invalid_option("ignore", ignore::NESTED_ENABLED, "expected boolean")
        })?;
    }
    if let Some(raw) = map.get(ignore::NESTED_FILENAME) {
        let name = raw.as_str().ok_or_else(|| {
            KibanError::invalid_option("ignore", ignore::NESTED_FILENAME, "expected string")
        })?;
        validate_nested_filename(name)?;
        name.clone_into(&mut cfg.nested_filename);
    }
    if let Some(raw) = map.get(ignore::MAX_NESTED_DEPTH) {
        let depth = raw
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                KibanError::invalid_option(
                    "ignore",
                    ignore::MAX_NESTED_DEPTH,
                    "expected non-negative integer",
                )
            })?;
        cfg.max_nested_depth = Some(depth);
    }
    if let Some(raw) = map.get(ignore::ON_UNUSED_IGNORE) {
        cfg.on_unused_ignore = parse_json_audit_level(ignore::ON_UNUSED_IGNORE, raw)?;
    }
    if let Some(raw) = map.get(ignore::ON_MISSING_REASON) {
        cfg.on_missing_reason = parse_json_audit_level(ignore::ON_MISSING_REASON, raw)?;
    }
    if let Some(raw) = map.get(ignore::NESTED_ON_UNUSED) {
        cfg.nested_on_unused = Some(parse_json_audit_level(ignore::NESTED_ON_UNUSED, raw)?);
    }
    if let Some(raw) = map.get(ignore::NESTED_ON_MISSING_REASON) {
        cfg.nested_on_missing_reason = Some(parse_json_audit_level(
            ignore::NESTED_ON_MISSING_REASON,
            raw,
        )?);
    }
    if let Some(raw) = map.get(ignore::NESTED_METADATA_KEYS) {
        let arr = raw.as_array().ok_or_else(|| {
            KibanError::invalid_option(
                "ignore",
                ignore::NESTED_METADATA_KEYS,
                "expected list of strings",
            )
        })?;
        let keys = arr
            .iter()
            .map(|entry| {
                let text = entry.as_str().ok_or_else(|| {
                    KibanError::invalid_option(
                        "ignore",
                        ignore::NESTED_METADATA_KEYS,
                        "expected list of strings",
                    )
                })?;
                validate_metadata_key(text)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if keys.is_empty() {
            return Err(KibanError::invalid_option(
                "ignore",
                ignore::NESTED_METADATA_KEYS,
                "must not be empty",
            ));
        }
        cfg.nested_metadata_keys = keys;
    }
    Ok(())
}

fn parse_json_audit_level(key: &str, val: &JsonValue) -> Result<AuditLevel, KibanError> {
    let raw = val
        .as_str()
        .ok_or_else(|| KibanError::invalid_option("ignore", key, "expected audit level string"))?;
    AuditLevel::parse(raw)
}
