mod convert;

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use kiban_core::{
    error::KibanError,
    luau_api::phase1::{self, check, component, overlay, profile, repo, rule, size_budget, tool},
    plan::{
        CheckSpec, ComponentSpec, OverlaySpec, ProfileSpec, RuleSpec, Severity, SizeBudgetOverride,
        TargetOs, ToolAdapterSpec,
    },
};
use mlua::{Error as LuaError, Function, Lua, Table, Value};

pub(crate) use self::convert::{json_to_lua, lua_value_to_json, read_luau_string_list};
pub(super) use self::convert::{lua_table_to_json, read_string_or_list};
use super::policy_builders::read_rule_allow_list;
use crate::sandbox::{CaptureMode, CheckCallbacks, PlanBuilder};

pub(super) fn bind_phase1_builders(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    capture_mode: CaptureMode,
) -> Result<(), KibanError> {
    bind_repo(lua, state)?;
    bind_use(lua, state)?;
    bind_disable(lua, state)?;
    bind_configure(lua, state)?;
    bind_rule(lua, state)?;
    bind_check(lua, state, capture_mode)?;
    bind_tool(lua, state)?;
    bind_component(lua, state)?;
    bind_profile(lua, state)?;
    bind_overlay(lua, state)?;
    bind_size_budget(lua, state)?;
    Ok(())
}

fn bind_repo(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::REPO,
            lua.create_function(move |_, tbl: Table| {
                if tbl.get::<Value>("exclude")? != Value::Nil {
                    return Err(LuaError::RuntimeError(
                        "`repo.exclude` is removed; migrate to ordered `ignore { ... }`".to_owned(),
                    ));
                }
                let branch = tbl.get::<Option<String>>(repo::DEFAULT_BRANCH)?;
                let generated = match tbl.get::<Option<Table>>(repo::GENERATED)? {
                    Some(gen_tbl) => read_luau_string_list(&gen_tbl)?,
                    None => Vec::new(),
                };
                let strict = tbl.get::<Option<bool>>(repo::STRICT)?;
                let mut builder = st.borrow_mut();
                if let Some(name) = branch {
                    builder.plan.repo.default_branch = Some(name);
                }
                if let Some(flag) = strict {
                    builder.plan.repo.strict = flag;
                }
                builder.plan.repo.generated.extend(generated);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_use(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::USE,
            lua.create_function(move |_, tbl: Table| {
                let packs = read_luau_string_list(&tbl)?;
                st.borrow_mut().plan.packs.extend(packs);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_disable(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::DISABLE,
            lua.create_function(move |_, tbl: Table| {
                let ids = read_luau_string_list(&tbl)?;
                st.borrow_mut().plan.disabled.extend(ids);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_configure(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::CONFIGURE,
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let mut visited = BTreeSet::new();
                    let json = lua_table_to_json(&tbl, 0, &mut visited)?;
                    inner.borrow_mut().plan.overrides.insert(id.clone(), json);
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_rule(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::RULE,
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let severity = match tbl.get::<Option<String>>(rule::SEVERITY)? {
                        Some(raw) => Severity::parse(&raw)
                            .map_err(|err| LuaError::RuntimeError(err.to_string()))?,
                        None => Severity::Error,
                    };
                    let lang: Option<String> = tbl.get(rule::LANG)?;
                    let files = read_string_or_list(&tbl, rule::FILES)?;
                    let on: Option<String> = tbl.get(rule::ON)?;
                    let pattern: Option<String> = tbl.get(rule::PATTERN)?;
                    let message: Option<String> = tbl.get(rule::MESSAGE)?;
                    let allow = read_rule_allow_list(&tbl)?;
                    let has_callback = tbl.get::<Option<Function>>(rule::MATCH)?.is_some();

                    let mut builder = inner.borrow_mut();
                    if !builder.seen_rule_ids.insert(id.clone()) {
                        return Err(LuaError::external(KibanError::duplicate_id(
                            "rule",
                            id.as_str(),
                        )));
                    }
                    let defined_in = builder.current_source.clone();
                    builder.plan.rules.push(RuleSpec {
                        id: id.clone(),
                        lang,
                        files,
                        on,
                        pattern,
                        severity,
                        message,
                        allow,
                        has_callback,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_check(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    capture_mode: CaptureMode,
) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::CHECK,
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |lua, tbl: Table| {
                    let os = parse_optional_os(&tbl, check::OS)?;
                    let globs = read_string_or_list(&tbl, check::GLOBS)?;
                    let tools = read_string_or_list(&tbl, check::TOOLS)?;
                    let cmd = read_string_or_list(&tbl, check::CMD)?;
                    let run_fn = tbl.get::<Option<Function>>(check::RUN)?;
                    let has_run = run_fn.is_some();
                    let has_fix = tbl.get::<Option<Function>>(check::FIX)?.is_some();

                    let callbacks = if matches!(capture_mode, CaptureMode::WithCallbacks) && has_run
                    {
                        let run = run_fn
                            .map(|func| lua.create_registry_value(func))
                            .transpose()?;
                        Some(CheckCallbacks { run })
                    } else {
                        None
                    };

                    let mut builder = inner.borrow_mut();
                    if !builder.seen_check_ids.insert(id.clone()) {
                        return Err(LuaError::external(KibanError::duplicate_id(
                            "check",
                            id.as_str(),
                        )));
                    }
                    let defined_in = builder.current_source.clone();
                    builder.plan.checks.push(CheckSpec {
                        id: id.clone(),
                        os,
                        globs,
                        tools,
                        cmd,
                        has_run,
                        has_fix,
                        defined_in,
                    });
                    if let Some(cb) = callbacks {
                        builder.check_callbacks.insert(id.clone(), cb);
                    }
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_tool(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::TOOL,
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let bin = tbl
                        .get::<Option<String>>(tool::BIN)?
                        .unwrap_or_else(|| id.clone());
                    let globs = read_string_or_list(&tbl, tool::GLOBS)?;

                    let mut builder = inner.borrow_mut();
                    let defined_in = builder.current_source.clone();
                    builder.plan.tools.push(ToolAdapterSpec {
                        id: id.clone(),
                        bin,
                        globs,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_component(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::COMPONENT,
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let path: String = tbl.get(component::PATH)?;
                    let packs = read_string_or_list(&tbl, component::USE)?;

                    let mut builder = inner.borrow_mut();
                    let defined_in = builder.current_source.clone();
                    builder.plan.components.push(ComponentSpec {
                        name: name.clone(),
                        path,
                        packs,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_profile(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::PROFILE,
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let os = parse_optional_os(&tbl, profile::OS)?;
                    let format: Option<String> = tbl.get(profile::FORMAT)?;
                    let run = read_string_or_list(&tbl, profile::RUN)?;
                    inner.borrow_mut().plan.profiles.insert(
                        name.clone(),
                        ProfileSpec {
                            name: name.clone(),
                            os,
                            format,
                            run,
                        },
                    );
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_overlay(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::OVERLAY,
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let disable = read_string_or_list(&tbl, overlay::DISABLE)?;
                    let run = read_string_or_list(&tbl, overlay::RUN)?;
                    inner.borrow_mut().plan.overlays.insert(
                        name.clone(),
                        OverlaySpec {
                            name: name.clone(),
                            disable,
                            run,
                        },
                    );
                    Ok(())
                })
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn bind_size_budget(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let st = Rc::clone(state);
    lua.globals()
        .set(
            phase1::SIZE_BUDGET,
            lua.create_function(move |_, tbl: Table| {
                let compressed_max_bytes = tbl
                    .get::<Option<i64>>(size_budget::COMPRESSED_MAX_BYTES)?
                    .map(|val| {
                        u64::try_from(val).ok().ok_or_else(|| {
                            LuaError::RuntimeError(
                                "size_budget.compressed_max_bytes must be a non-negative integer"
                                    .to_owned(),
                            )
                        })
                    })
                    .transpose()?;
                let unpacked_max_bytes = tbl
                    .get::<Option<i64>>(size_budget::UNPACKED_MAX_BYTES)?
                    .map(|val| {
                        u64::try_from(val).ok().ok_or_else(|| {
                            LuaError::RuntimeError(
                                "size_budget.unpacked_max_bytes must be a non-negative integer"
                                    .to_owned(),
                            )
                        })
                    })
                    .transpose()?;
                let compression_level = tbl
                    .get::<Option<i64>>(size_budget::COMPRESSION_LEVEL)?
                    .map(|val| {
                        u8::try_from(val)
                            .ok()
                            .filter(|&lvl| (1..=9).contains(&lvl))
                            .ok_or_else(|| {
                                LuaError::RuntimeError(
                                    "size_budget.compression_level must be between 1 and 9"
                                        .to_owned(),
                                )
                            })
                    })
                    .transpose()?;
                let warn_ratio = tbl
                    .get::<Option<f64>>(size_budget::WARN_RATIO)?
                    .map(|val| {
                        if val.is_finite() && val > 0.0 && val <= 1.0 {
                            Ok(val)
                        } else {
                            Err(LuaError::RuntimeError(
                                "size_budget.warn_ratio must be in (0.0, 1.0]".to_owned(),
                            ))
                        }
                    })
                    .transpose()?;

                let entry = SizeBudgetOverride {
                    compressed_max_bytes,
                    unpacked_max_bytes,
                    compression_level,
                    warn_ratio,
                };
                st.borrow_mut()
                    .plan
                    .size_budget
                    .get_or_insert_with(SizeBudgetOverride::default)
                    .merge_from(&entry);
                Ok(())
            })
            .map_err(|err| KibanError::luau(None, err.to_string()))?,
        )
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

fn parse_optional_os(tbl: &Table, key: &str) -> mlua::Result<Option<TargetOs>> {
    tbl.get::<Option<String>>(key)?
        .map(|raw| TargetOs::parse(&raw).map_err(|err| LuaError::RuntimeError(err.to_string())))
        .transpose()
}
