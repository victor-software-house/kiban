//! Phase 1 pure Luau sandbox evaluator producing an immutable [`Plan`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, RegistryKey, Table, Value, VmState};

use crate::error::KibanError;
use crate::loader::{ConfigSource, PackSource, discover_config_sources};
use crate::luaurc::LuauRc;
use crate::plan::{
    CheckSpec, ComponentSpec, OverlaySpec, Plan, ProfileSpec, RepoSettings, RuleSpec, Severity,
    TargetOs, ToolAdapterSpec,
};

const PHASE1_CPU_CAP: Duration = Duration::from_millis(10);

#[derive(Default)]
struct PlanBuilder {
    repo: RepoSettings,
    packs: Vec<String>,
    disabled: BTreeSet<String>,
    overrides: BTreeMap<String, serde_json::Value>,
    rules: Vec<RuleSpec>,
    checks: Vec<CheckSpec>,
    tools: Vec<ToolAdapterSpec>,
    components: Vec<ComponentSpec>,
    profiles: BTreeMap<String, ProfileSpec>,
    overlays: BTreeMap<String, OverlaySpec>,
    seen_rule_ids: BTreeSet<String>,
    seen_check_ids: BTreeSet<String>,
    current_source: String,
}

struct RequireState {
    repo_root: PathBuf,
    luaurc: LuauRc,
    caller_stack: Vec<PathBuf>,
    loading: BTreeSet<PathBuf>,
    cached: BTreeMap<PathBuf, RegistryKey>,
}

/// Evaluates `kiban.luau` or `.kiban/` inside a pure Phase 1 Luau sandbox.
///
/// Phase 1 enforces `lua.sandbox(true)`, a `10 ms` CPU cap, and zero I/O
/// globals (`os`, `io`, `git`, `fs`, `proc`, `cargo`, `env` are absent). `run`,
/// `fix`, and `match` callbacks are recorded without executing.
///
/// # Errors
///
/// Returns [`KibanError`] on missing or invalid config, `.luaurc` errors,
/// forbidden `../` requires, unknown packs, duplicate IDs, or Luau runtime
/// errors.
pub fn evaluate_plan(repo_root: &Path, pack_source: &dyn PackSource) -> Result<Plan, KibanError> {
    let start = Instant::now();
    let luaurc = LuauRc::load(repo_root)?;
    let sources = discover_config_sources(repo_root)?;

    let mut hasher = blake3::Hasher::new();
    for src in &sources {
        hasher.update(src.display_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(src.digest.as_bytes());
        hasher.update(b"\n");
    }
    let config_digest = hasher.finalize().to_hex().to_string();

    let lua = Lua::new();
    let state = Rc::new(RefCell::new(PlanBuilder::default()));
    let req_state = Rc::new(RefCell::new(RequireState {
        repo_root: repo_root.to_path_buf(),
        luaurc,
        caller_stack: Vec::new(),
        loading: BTreeSet::new(),
        cached: BTreeMap::new(),
    }));

    strip_impure_globals(&lua)?;
    bind_require(&lua, &req_state)?;
    bind_phase1_builders(&lua, &state)?;

    lua.sandbox(true)
        .map_err(|source| KibanError::Luau { path: None, source })?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(mlua::Error::RuntimeError(
                "Phase 1 CPU budget exceeded (10 ms)".to_owned(),
            ))
        } else {
            Ok(VmState::Continue)
        }
    });

    for src in &sources {
        eval_config_source(&lua, &state, &req_state, src)?;
    }

    lua.remove_interrupt();

    let built = state.borrow();
    for pack in &built.packs {
        if !pack_source.has_pack(pack) {
            return Err(KibanError::Plan(format!(
                "unknown pack {pack:?}; built-in packs start with '@std/' or a known stack name"
            )));
        }
    }

    let elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    Ok(Plan {
        sources: sources.into_iter().map(|s| s.display_path).collect(),
        config_digest,
        plan_micros: elapsed_micros,
        repo: built.repo.clone(),
        packs: built.packs.clone(),
        disabled: built.disabled.clone(),
        overrides: built.overrides.clone(),
        rules: built.rules.clone(),
        checks: built.checks.clone(),
        tools: built.tools.clone(),
        components: built.components.clone(),
        profiles: built.profiles.clone(),
        overlays: built.overlays.clone(),
    })
}

fn strip_impure_globals(lua: &Lua) -> Result<(), KibanError> {
    let globals = lua.globals();
    for name in ["os", "io", "dofile", "loadfile", "collectgarbage"] {
        globals
            .set(name, Value::Nil)
            .map_err(|source| KibanError::Luau { path: None, source })?;
    }
    Ok(())
}

fn eval_config_source(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    req_state: &Rc<RefCell<RequireState>>,
    src: &ConfigSource,
) -> Result<(), KibanError> {
    state
        .borrow_mut()
        .current_source
        .clone_from(&src.display_path);
    req_state.borrow_mut().caller_stack.push(src.path.clone());
    let result = lua
        .load(&src.source)
        .set_name(format!("@{}", src.display_path))
        .exec();
    let _ = req_state.borrow_mut().caller_stack.pop();
    result.map_err(|source| KibanError::Luau {
        path: Some(src.path.clone()),
        source,
    })
}

fn bind_require(lua: &Lua, req_state: &Rc<RefCell<RequireState>>) -> Result<(), KibanError> {
    let req_ref = Rc::clone(req_state);
    let require_fn = lua
        .create_function(move |lua, specifier: String| {
            let target = {
                let st = req_ref.borrow();
                let caller = st
                    .caller_stack
                    .last()
                    .map_or(st.repo_root.as_path(), PathBuf::as_path);
                st.luaurc
                    .resolve_require(&st.repo_root, caller, &specifier)
                    .map_err(|err| mlua::Error::RuntimeError(err.to_string()))?
            };

            if let Some(val) = {
                let st = req_ref.borrow();
                st.cached
                    .get(&target)
                    .map(|key| lua.registry_value::<Value>(key))
            } {
                return val;
            }

            {
                let mut st = req_ref.borrow_mut();
                if !st.loading.insert(target.clone()) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "circular require detected: {}",
                        target.display()
                    )));
                }
                st.caller_stack.push(target.clone());
            }

            let source = fs::read_to_string(&target).map_err(|err| {
                let mut st = req_ref.borrow_mut();
                let _ = st.caller_stack.pop();
                st.loading.remove(&target);
                mlua::Error::RuntimeError(format!("{}: {err}", target.display()))
            })?;

            let eval_result: mlua::Result<Value> = lua
                .load(&source)
                .set_name(format!("@{}", target.display()))
                .eval();

            {
                let mut st = req_ref.borrow_mut();
                let _ = st.caller_stack.pop();
                st.loading.remove(&target);
            }

            let value = eval_result?;
            let key = lua.create_registry_value(value.clone())?;
            req_ref.borrow_mut().cached.insert(target, key);
            Ok(value)
        })
        .map_err(|source| KibanError::Luau { path: None, source })?;

    lua.globals()
        .set("require", require_fn)
        .map_err(|source| KibanError::Luau { path: None, source })
}

fn bind_phase1_builders(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let globals = lua.globals();

    // repo { default_branch = "main", generated = { ... } }
    let st = Rc::clone(state);
    globals
        .set(
            "repo",
            lua.create_function(move |_, tbl: Table| {
                let mut b = st.borrow_mut();
                if let Some(branch) = tbl.get::<Option<String>>("default_branch")? {
                    b.repo.default_branch = Some(branch);
                }
                if let Some(gen_tbl) = tbl.get::<Option<Table>>("generated")? {
                    b.repo.generated.extend(read_string_list(&gen_tbl)?);
                }
                Ok(())
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // use { "@std/rust-workspace", ... }
    let st = Rc::clone(state);
    globals
        .set(
            "use",
            lua.create_function(move |_, tbl: Table| {
                let packs = read_string_list(&tbl)?;
                st.borrow_mut().packs.extend(packs);
                Ok(())
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // disable { "rust/placeholder-name", ... }
    let st = Rc::clone(state);
    globals
        .set(
            "disable",
            lua.create_function(move |_, tbl: Table| {
                let ids = read_string_list(&tbl)?;
                st.borrow_mut().disabled.extend(ids);
                Ok(())
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    bind_named_builders(lua, state)?;
    Ok(())
}

fn bind_named_builders(lua: &Lua, state: &Rc<RefCell<PlanBuilder>>) -> Result<(), KibanError> {
    let globals = lua.globals();

    // configure "<id>" { ... }
    let st = Rc::clone(state);
    globals
        .set(
            "configure",
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let json = lua_table_to_json(&tbl)?;
                    inner.borrow_mut().overrides.insert(id.clone(), json);
                    Ok(())
                })
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // rule "<id>" { ... }
    let st = Rc::clone(state);
    globals
        .set(
            "rule",
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let mut b = inner.borrow_mut();
                    if !b.seen_rule_ids.insert(id.clone()) {
                        return Err(mlua::Error::RuntimeError(format!(
                            "duplicate rule id {id:?}"
                        )));
                    }
                    let severity = match tbl.get::<Option<String>>("severity")? {
                        Some(raw) => Severity::parse(&raw)
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?,
                        None => Severity::Error,
                    };
                    let files = read_string_or_list(&tbl, "files")?;
                    let has_callback = tbl.get::<Option<Function>>("match")?.is_some();
                    let defined_in = b.current_source.clone();
                    b.rules.push(RuleSpec {
                        id: id.clone(),
                        lang: tbl.get("lang")?,
                        files,
                        on: tbl.get("on")?,
                        pattern: tbl.get("pattern")?,
                        severity,
                        message: tbl.get("message")?,
                        has_callback,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // check "<id>" { ... }
    let st = Rc::clone(state);
    globals
        .set(
            "check",
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let mut b = inner.borrow_mut();
                    if !b.seen_check_ids.insert(id.clone()) {
                        return Err(mlua::Error::RuntimeError(format!(
                            "duplicate check id {id:?}"
                        )));
                    }
                    let os = match tbl.get::<Option<String>>("os")? {
                        Some(raw) => Some(
                            TargetOs::parse(&raw)
                                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?,
                        ),
                        None => None,
                    };
                    let globs = read_string_or_list(&tbl, "globs")?;
                    let tools = read_string_or_list(&tbl, "tools")?;
                    let cmd = read_string_or_list(&tbl, "cmd")?;
                    let has_run = tbl.get::<Option<Function>>("run")?.is_some();
                    let has_fix = tbl.get::<Option<Function>>("fix")?.is_some();
                    let defined_in = b.current_source.clone();
                    b.checks.push(CheckSpec {
                        id: id.clone(),
                        os,
                        globs,
                        tools,
                        cmd,
                        has_run,
                        has_fix,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // tool "<id>" { bin = "...", globs = { ... } }
    let st = Rc::clone(state);
    globals
        .set(
            "tool",
            lua.create_function(move |lua, id: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let mut b = inner.borrow_mut();
                    let bin = tbl
                        .get::<Option<String>>("bin")?
                        .unwrap_or_else(|| id.clone());
                    let globs = read_string_or_list(&tbl, "globs")?;
                    let defined_in = b.current_source.clone();
                    b.tools.push(ToolAdapterSpec {
                        id: id.clone(),
                        bin,
                        globs,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // component "<name>" { path = "...", use = { ... } }
    let st = Rc::clone(state);
    globals
        .set(
            "component",
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let mut b = inner.borrow_mut();
                    let path: String = tbl.get("path")?;
                    let packs = read_string_or_list(&tbl, "use")?;
                    let defined_in = b.current_source.clone();
                    b.components.push(ComponentSpec {
                        name: name.clone(),
                        path,
                        packs,
                        defined_in,
                    });
                    Ok(())
                })
            })
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // profile "<name>" { os = "...", format = "...", run = { ... } }
    let st = Rc::clone(state);
    globals
        .set(
            "profile",
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let os = match tbl.get::<Option<String>>("os")? {
                        Some(raw) => Some(
                            TargetOs::parse(&raw)
                                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?,
                        ),
                        None => None,
                    };
                    let format: Option<String> = tbl.get("format")?;
                    let run = read_string_or_list(&tbl, "run")?;
                    inner.borrow_mut().profiles.insert(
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
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    // overlay "<name>" { disable = { ... }, run = { ... } }
    let st = Rc::clone(state);
    globals
        .set(
            "overlay",
            lua.create_function(move |lua, name: String| {
                let inner = Rc::clone(&st);
                lua.create_function(move |_, tbl: Table| {
                    let disable = read_string_or_list(&tbl, "disable")?;
                    let run = read_string_or_list(&tbl, "run")?;
                    inner.borrow_mut().overlays.insert(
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
            .map_err(|source| KibanError::Luau { path: None, source })?,
        )
        .map_err(|source| KibanError::Luau { path: None, source })?;

    Ok(())
}

fn read_string_list(tbl: &Table) -> mlua::Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in tbl.sequence_values::<String>() {
        out.push(entry?);
    }
    Ok(out)
}

fn read_string_or_list(tbl: &Table, key: &str) -> mlua::Result<Vec<String>> {
    match tbl.get::<Value>(key)? {
        Value::Nil => Ok(Vec::new()),
        Value::String(s) => Ok(vec![s.to_str()?.to_owned()]),
        Value::Table(list) => read_string_list(&list),
        other => Err(mlua::Error::RuntimeError(format!(
            "field {key:?} must be a string or list of strings, got {}",
            other.type_name()
        ))),
    }
}

fn lua_value_to_json(val: Value) -> mlua::Result<serde_json::Value> {
    match val {
        Value::Nil => Ok(serde_json::Value::Null),
        Value::Boolean(b) => Ok(serde_json::Value::Bool(b)),
        Value::Integer(n) => Ok(serde_json::Value::Number(n.into())),
        Value::Number(n) => serde_json::Number::from_f64(n)
            .map(serde_json::Value::Number)
            .ok_or_else(|| mlua::Error::RuntimeError("non-finite number in config".to_owned())),
        Value::String(s) => Ok(serde_json::Value::String(s.to_str()?.to_owned())),
        Value::Table(tbl) => lua_table_to_json(&tbl),
        other => Err(mlua::Error::RuntimeError(format!(
            "unsupported config value type {}",
            other.type_name()
        ))),
    }
}

fn lua_table_to_json(tbl: &Table) -> mlua::Result<serde_json::Value> {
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
            arr.push(lua_value_to_json(item?)?);
        }
        return Ok(serde_json::Value::Array(arr));
    }

    let mut map = serde_json::Map::new();
    for pair in tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        map.insert(k, lua_value_to_json(v)?);
    }
    Ok(serde_json::Value::Object(map))
}
