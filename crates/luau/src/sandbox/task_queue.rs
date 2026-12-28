//! Phase 1 Luau builder for `task_queue { ... }` and `configure "task_queue"`.

use std::{cell::RefCell, rc::Rc};

use kiban_core::{
    error::KibanError,
    luau_api::phase1::{self, task_queue},
    plan::{AuditLevel, TaskQueueConfig, TaskQueueSchema, validate_task_source},
};
use mlua::{Error as LuaError, Function, Lua, Table, Value};
use serde_json::Value as JsonValue;

use super::{
    CaptureMode, PlanBuilder,
    builders::{read_luau_string_list, read_string_or_list},
};

const KNOWN_TOP_KEYS: &[&str] = &[
    task_queue::ENABLED,
    task_queue::SOURCES,
    task_queue::SCHEMA,
    task_queue::ITEMS_PATH,
    task_queue::ID_FIELD,
    task_queue::STATUS_FIELD,
    task_queue::CRITERIA_FIELD,
    task_queue::OPEN_STATUSES,
    task_queue::CLOSED_STATUSES,
    task_queue::ON_UNKNOWN_TASK,
    task_queue::ON_CLOSED_TASK,
    task_queue::ON_MISSING_REMOVAL_CRITERIA,
    task_queue::REMOVAL_CRITERIA_PATTERN,
    task_queue::REQUIRE_TASK_FOR_RULES,
    task_queue::REQUIRE_TASK_ON_IGNORE,
    task_queue::ON_MISSING_SOURCE,
    task_queue::RESOLVE,
];

const KNOWN_SCHEMA_KEYS: &[&str] = &[
    task_queue::ITEMS_PATH,
    task_queue::ID_FIELD,
    task_queue::STATUS_FIELD,
    task_queue::CRITERIA_FIELD,
    task_queue::OPEN_STATUSES,
    task_queue::CLOSED_STATUSES,
];

pub(super) fn bind_task_queue(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    capture_mode: CaptureMode,
) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::TASK_QUEUE,
            lua.create_function(move |lua, tbl: Table| {
                reject_unknown_keys(&tbl, "task_queue", KNOWN_TOP_KEYS)?;
                let mut builder = st.borrow_mut();
                apply_luau_table(lua, &tbl, capture_mode, &mut builder)?;
                builder
                    .plan
                    .task_queue
                    .validate()
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

pub(super) fn apply_configure_task_queue_override(
    cfg: &mut TaskQueueConfig,
    val: &JsonValue,
) -> Result<(), KibanError> {
    cfg.apply_json_override(val)
}

fn apply_luau_table(
    lua: &Lua,
    tbl: &Table,
    capture_mode: CaptureMode,
    builder: &mut PlanBuilder,
) -> mlua::Result<()> {
    let cfg = &mut builder.plan.task_queue;
    if let Some(enabled) = tbl.get::<Option<bool>>(task_queue::ENABLED)? {
        cfg.enabled = Some(enabled);
    }
    if tbl.contains_key(task_queue::SOURCES)? {
        let sources = read_string_or_list(tbl, task_queue::SOURCES)?;
        for src in &sources {
            validate_task_source(src).map_err(|err| LuaError::RuntimeError(err.to_string()))?;
        }
        cfg.sources = Some(sources);
    }
    if let Some(schema_tbl) = tbl.get::<Option<Table>>(task_queue::SCHEMA)? {
        reject_unknown_keys(&schema_tbl, "task_queue.schema", KNOWN_SCHEMA_KEYS)?;
        apply_schema_fields(&schema_tbl, &mut cfg.schema)?;
    }
    apply_schema_fields(tbl, &mut cfg.schema)?;
    if let Some(level) = parse_optional_audit(tbl, task_queue::ON_UNKNOWN_TASK)? {
        cfg.on_unknown_task = level;
    }
    if let Some(level) = parse_optional_audit(tbl, task_queue::ON_CLOSED_TASK)? {
        cfg.on_closed_task = level;
    }
    if let Some(level) = parse_optional_audit(tbl, task_queue::ON_MISSING_REMOVAL_CRITERIA)? {
        cfg.on_missing_removal_criteria = level;
    }
    if let Some(pattern) = tbl.get::<Option<String>>(task_queue::REMOVAL_CRITERIA_PATTERN)? {
        cfg.removal_criteria_pattern = (!pattern.trim().is_empty()).then_some(pattern);
    }
    if tbl.contains_key(task_queue::REQUIRE_TASK_FOR_RULES)? {
        cfg.require_task_for_rules = read_string_or_list(tbl, task_queue::REQUIRE_TASK_FOR_RULES)?;
    }
    if let Some(flag) = tbl.get::<Option<bool>>(task_queue::REQUIRE_TASK_ON_IGNORE)? {
        cfg.require_task_on_ignore = flag;
    }
    if let Some(level) = parse_optional_audit(tbl, task_queue::ON_MISSING_SOURCE)? {
        cfg.on_missing_source = level;
    }
    if let Some(resolve_fn) = tbl.get::<Option<Function>>(task_queue::RESOLVE)? {
        cfg.has_resolver = true;
        if matches!(capture_mode, CaptureMode::WithCallbacks) {
            let key = lua.create_registry_value(resolve_fn)?;
            builder.task_resolvers.push(key);
        }
    }
    Ok(())
}

fn apply_schema_fields(tbl: &Table, schema: &mut TaskQueueSchema) -> mlua::Result<()> {
    if let Some(items_path) = tbl.get::<Option<String>>(task_queue::ITEMS_PATH)? {
        schema.items_path = Some(items_path);
    }
    if let Some(id_field) = tbl.get::<Option<String>>(task_queue::ID_FIELD)? {
        schema.id_field = id_field;
    }
    if let Some(status_field) = tbl.get::<Option<String>>(task_queue::STATUS_FIELD)? {
        schema.status_field = status_field;
    }
    if let Some(criteria_field) = tbl.get::<Option<String>>(task_queue::CRITERIA_FIELD)? {
        schema.criteria_field = criteria_field;
    }
    if let Some(open_tbl) = tbl.get::<Option<Table>>(task_queue::OPEN_STATUSES)? {
        schema.open_statuses = read_luau_string_list(&open_tbl)?;
    }
    if let Some(closed_tbl) = tbl.get::<Option<Table>>(task_queue::CLOSED_STATUSES)? {
        schema.closed_statuses = read_luau_string_list(&closed_tbl)?;
    }
    Ok(())
}

fn parse_optional_audit(tbl: &Table, key: &str) -> mlua::Result<Option<AuditLevel>> {
    tbl.get::<Option<String>>(key)?
        .map(|raw| AuditLevel::parse(&raw).map_err(|err| LuaError::RuntimeError(err.to_string())))
        .transpose()
}

fn reject_unknown_keys(tbl: &Table, section: &str, allowed: &[&str]) -> mlua::Result<()> {
    for pair in tbl.pairs::<Value, Value>() {
        let (key, _) = pair?;
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "mlua::Value has many non-string variants rejected uniformly"
        )]
        let key_name = match key {
            Value::String(text) => text.to_str()?.to_owned(),
            other => {
                return Err(LuaError::external(KibanError::invalid_setting(
                    section,
                    other.type_name(),
                    "string option key",
                )));
            }
        };
        if !allowed.contains(&key_name.as_str()) {
            return Err(LuaError::external(KibanError::unknown_option(
                section, key_name,
            )));
        }
    }
    Ok(())
}
