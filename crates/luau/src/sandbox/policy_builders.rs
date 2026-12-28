//! Phase 1 Luau builders for `ignore`, `sanity`, and legacy `exclude`
//! rejection.

use std::{cell::RefCell, rc::Rc};

use kiban_core::{
    error::KibanError,
    luau_api::phase1::{self, ignore, rule, sanity},
    plan::{AuditLevel, IgnoreEntry},
};
use mlua::{Error as LuaError, Lua, Table, Value};

use super::builders::{read_luau_string_list, read_string_or_list};
use crate::sandbox::PlanBuilder;

pub(super) fn bind_policy_builders(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
) -> Result<(), KibanError> {
    bind_ignore(lua, state)?;
    bind_legacy_exclude_rejection(lua)?;
    bind_sanity(lua, state)?;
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
                    #[expect(
                        clippy::wildcard_enum_match_arm,
                        reason = "mlua::Value has many non-string/table variants rejected uniformly"
                    )]
                    match pair? {
                        Value::String(raw) => {
                            entries.push(IgnoreEntry {
                                paths: vec![raw.to_str()?.to_owned()],
                                reason: None,
                                task: None,
                                on_unused: None,
                            });
                        }
                        Value::Table(item) => {
                            let paths = read_string_or_list(&item, ignore::PATHS)?;
                            if paths.is_empty() {
                                return Err(LuaError::RuntimeError(
                                    "ignore table entry must set non-empty `paths`".to_owned(),
                                ));
                            }
                            let reason = item.get::<Option<String>>(ignore::REASON)?;
                            let task = item.get::<Option<String>>(ignore::TASK)?;
                            let on_unused = item
                                .get::<Option<String>>(ignore::ON_UNUSED)?
                                .map(|raw| {
                                    AuditLevel::parse(&raw)
                                        .map_err(|err| LuaError::RuntimeError(err.to_string()))
                                })
                                .transpose()?;
                            entries.push(IgnoreEntry {
                                paths,
                                reason,
                                task,
                                on_unused,
                            });
                        }
                        other => {
                            return Err(LuaError::external(KibanError::invalid_setting(
                                "ignore entry",
                                other.type_name(),
                                "string or table",
                            )));
                        }
                    }
                }
                let mut builder = st.borrow_mut();
                if let Some(raw_unused) = tbl.get::<Option<String>>("on_unused_ignore")? {
                    let level = AuditLevel::parse(&raw_unused)
                        .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                    builder.audit.unused_ignore = Some(level);
                }
                if let Some(raw_missing) = tbl.get::<Option<String>>("on_missing_reason")? {
                    let level = AuditLevel::parse(&raw_missing)
                        .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                    builder.audit.missing_ignore_reason = Some(level);
                }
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
