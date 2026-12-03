//! Phase 1 pure Luau sandbox evaluator producing an immutable [`Plan`].

mod builders;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use std::{fs, mem};

use blake3::Hasher;
use mlua::{Error as LuaError, Lua, RegistryKey, Value, VmState};

use self::builders::bind_phase1_builders;
use crate::error::KibanError;
use crate::loader::{ConfigSource, PackSource, discover_config_sources};
use crate::luaurc::LuauRc;
use crate::plan::{
    CheckSpec, ComponentSpec, OverlaySpec, Plan, ProfileSpec, RepoSettings, RuleSpec,
    ToolAdapterSpec,
};

const PHASE1_CPU_CAP: Duration = Duration::from_millis(10);

#[derive(Default)]
pub(super) struct PlanBuilder {
    pub(super) repo: RepoSettings,
    pub(super) packs: Vec<String>,
    pub(super) disabled: BTreeSet<String>,
    pub(super) overrides: BTreeMap<String, serde_json::Value>,
    pub(super) rules: Vec<RuleSpec>,
    pub(super) checks: Vec<CheckSpec>,
    pub(super) tools: Vec<ToolAdapterSpec>,
    pub(super) components: Vec<ComponentSpec>,
    pub(super) profiles: BTreeMap<String, ProfileSpec>,
    pub(super) overlays: BTreeMap<String, OverlaySpec>,
    pub(super) seen_rule_ids: BTreeSet<String>,
    pub(super) seen_check_ids: BTreeSet<String>,
    pub(super) current_source: String,
}

struct RequireState {
    repo_root: PathBuf,
    canonical_root: PathBuf,
    luaurc: LuauRc,
    caller_stack: Vec<PathBuf>,
    loading: BTreeSet<PathBuf>,
    cached: BTreeMap<PathBuf, RegistryKey>,
    required_digests: BTreeMap<String, String>,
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
    let luaurc_digest = luaurc.digest.clone();
    let sources = discover_config_sources(repo_root)?;
    let canonical_root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());

    let lua = Lua::new();
    let state = Rc::new(RefCell::new(PlanBuilder::default()));
    let req_state = Rc::new(RefCell::new(RequireState {
        repo_root: repo_root.to_path_buf(),
        canonical_root,
        luaurc,
        caller_stack: Vec::new(),
        loading: BTreeSet::new(),
        cached: BTreeMap::new(),
        required_digests: BTreeMap::new(),
    }));

    strip_impure_globals(&lua)?;
    bind_require(&lua, &state, &req_state)?;
    bind_phase1_builders(&lua, &state)?;

    lua.sandbox(true)
        .map_err(|source| KibanError::Luau { path: None, source })?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(LuaError::RuntimeError(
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

    let config_digest = compute_config_digest(
        luaurc_digest.as_deref(),
        &sources,
        &req_state.borrow().required_digests,
    );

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

fn compute_config_digest(
    luaurc_digest: Option<&str>,
    sources: &[ConfigSource],
    required_digests: &BTreeMap<String, String>,
) -> String {
    let mut hasher = Hasher::new();
    if let Some(rc_digest) = luaurc_digest {
        hasher.update(b".luaurc\0");
        hasher.update(rc_digest.as_bytes());
        hasher.update(b"\n");
    }
    for src in sources {
        hasher.update(src.display_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(src.digest.as_bytes());
        hasher.update(b"\n");
    }
    for (display_path, digest) in required_digests {
        hasher.update(b"require:");
        hasher.update(display_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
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

fn bind_require(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    req_state: &Rc<RefCell<RequireState>>,
) -> Result<(), KibanError> {
    let state_ref = Rc::clone(state);
    let req_ref = Rc::clone(req_state);
    let require_fn = lua
        .create_function(move |lua, specifier: String| {
            let (target, display_path) = {
                let st = req_ref.borrow();
                let caller = st
                    .caller_stack
                    .last()
                    .map_or(st.repo_root.as_path(), PathBuf::as_path);
                let resolved = st
                    .luaurc
                    .resolve_require(&st.repo_root, caller, &specifier)
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                let display = resolved
                    .strip_prefix(&st.canonical_root)
                    .unwrap_or(&resolved)
                    .to_string_lossy()
                    .replace('\\', "/");
                (resolved, display)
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
                    return Err(LuaError::RuntimeError(format!(
                        "circular require detected: {display_path}"
                    )));
                }
                st.caller_stack.push(target.clone());
            }

            let source = fs::read_to_string(&target).map_err(|err| {
                let mut st = req_ref.borrow_mut();
                let _ = st.caller_stack.pop();
                st.loading.remove(&target);
                LuaError::RuntimeError(format!("{display_path}: {err}"))
            })?;

            let digest = blake3::hash(source.as_bytes()).to_hex().to_string();
            req_ref
                .borrow_mut()
                .required_digests
                .insert(display_path.clone(), digest);

            let previous_source = {
                let mut builder = state_ref.borrow_mut();
                mem::replace(&mut builder.current_source, display_path.clone())
            };

            let eval_result: mlua::Result<Value> = lua
                .load(&source)
                .set_name(format!("@{display_path}"))
                .eval();

            state_ref.borrow_mut().current_source = previous_source;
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
