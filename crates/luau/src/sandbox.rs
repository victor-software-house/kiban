//! Runs Phase 1 Luau files in a pure sandbox to build a [`Plan`].

mod artifacts_builder;
pub(crate) mod builders;
mod policy_builders;
mod task_queue;
#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs, mem,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use blake3::Hasher;
use kiban_core::{
    error::KibanError,
    pack::{ExternalPack, PackSource},
    plan::{AuditLevel, GrammarsConfig, Plan, RuleSpec},
};
use mlua::{Error as LuaError, Lua, RegistryKey, Value, VmState};

use self::{
    builders::bind_phase1_builders,
    policy_builders::{apply_configure_ignore_override, bind_policy_builders},
    task_queue::{apply_configure_task_queue_override, bind_task_queue},
};
use crate::{
    loader::{ConfigSource, discover_config_sources},
    luaurc::LuauRc,
};

#[cfg(debug_assertions)]
const PHASE1_CPU_CAP: Duration = Duration::from_millis(100);
#[cfg(not(debug_assertions))]
const PHASE1_CPU_CAP: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureMode {
    PlanOnly,
    WithCallbacks,
}

pub(crate) struct CheckCallbacks {
    pub(crate) run: Option<RegistryKey>,
}

pub(crate) struct EvaluatedSandbox {
    pub(crate) lua: Lua,
    pub(crate) plan: Plan,
    pub(crate) check_callbacks: BTreeMap<String, CheckCallbacks>,
    pub(crate) task_resolvers: Vec<RegistryKey>,
}

/// Optional explicit audit-level overrides collected during Phase 1.
#[derive(Default)]
pub(super) struct AuditLevelOverrides {
    pub(super) unused_ignore: Option<AuditLevel>,
    pub(super) missing_ignore_reason: Option<AuditLevel>,
    pub(super) unused_disable: Option<AuditLevel>,
    pub(super) missing_disable_reason: Option<AuditLevel>,
}

impl PlanBuilder {
    fn build_sandbox(
        &mut self,
        lua: Lua,
        sources: Vec<ConfigSource>,
        config_digest: String,
        elapsed_micros: u64,
    ) -> Result<EvaluatedSandbox, KibanError> {
        let mut plan = mem::take(&mut self.plan);
        let default_audit = if plan.is_strict() { AuditLevel::Error } else { AuditLevel::Warn };
        plan.sources = sources.into_iter().map(|s| s.display_path).collect();
        plan.config_digest = config_digest;
        plan.elapsed_micros = elapsed_micros;
        plan.ignore.on_unused_ignore = self.audit.unused_ignore.unwrap_or(default_audit);
        plan.ignore.on_missing_reason = self.audit.missing_ignore_reason.unwrap_or(default_audit);
        plan.disable_config.on_unused_disable = self.audit.unused_disable.unwrap_or(default_audit);
        plan.disable_config.on_missing_reason =
            self.audit.missing_disable_reason.unwrap_or(default_audit);
        if let Some(ignore_ov) = plan.overrides.get("ignore").cloned() {
            apply_configure_ignore_override(&mut plan.ignore, &ignore_ov)?;
        }
        if let Some(task_ov) = plan
            .overrides
            .get("task_queue")
            .or_else(|| plan.overrides.get("task-queue"))
            .cloned()
        {
            apply_configure_task_queue_override(&mut plan.task_queue, &task_ov)?;
        }
        if let Some(grammars_ov) = plan.overrides.get("grammars").cloned() {
            let parsed = GrammarsConfig::from_json_override(&grammars_ov)?;
            plan.grammars.merge_from(parsed);
        }
        Ok(EvaluatedSandbox {
            lua,
            plan,
            check_callbacks: mem::take(&mut self.check_callbacks),
            task_resolvers: mem::take(&mut self.task_resolvers),
        })
    }
}

#[derive(Default)]
pub(super) struct PlanBuilder {
    pub(super) plan: Plan,
    pub(super) audit: AuditLevelOverrides,
    pub(super) seen_rule_ids: BTreeSet<String>,
    pub(super) seen_check_ids: BTreeSet<String>,
    pub(super) check_callbacks: BTreeMap<String, CheckCallbacks>,
    pub(super) task_resolvers: Vec<RegistryKey>,
    pub(super) current_source: String,
}

#[derive(Clone)]
struct CallerFrame {
    file: PathBuf,
    root: PathBuf,
    canonical_root: PathBuf,
    luaurc: LuauRc,
    display_prefix: Option<String>,
}

struct RequireState {
    default_frame: CallerFrame,
    caller_stack: Vec<CallerFrame>,
    loading: BTreeSet<PathBuf>,
    cached: BTreeMap<PathBuf, RegistryKey>,
    required_digests: BTreeMap<String, String>,
}

/// Runs `kiban.luau` or `.kiban/` in a pure Phase 1 Luau sandbox.
///
/// Sets `lua.sandbox(true)` and a `10 ms` CPU cap.
///
/// Strips `os`, `io`, `dofile`, `loadfile`, and `collectgarbage`. Records
/// `run`, `fix`, and `match` callbacks without running them.
///
/// # Errors
///
/// Fails with [`KibanError`] on bad config, blocked imports, or Luau errors.
pub fn evaluate_plan(repo_root: &Path, pack_source: &dyn PackSource) -> Result<Plan, KibanError> {
    let evaluated = evaluate_sandbox(repo_root, pack_source, CaptureMode::PlanOnly)?;
    Ok(evaluated.plan)
}

/// Evaluates one standalone Luau rule file inside the pure Phase 1 sandbox
/// (`10 ms` release CPU cap, no IO) and returns the declared [`RuleSpec`] list.
///
/// # Errors
///
/// Fails with [`KibanError`] on Luau syntax, sandbox, or CPU-budget errors.
pub fn evaluate_rule_source(source: &str, display_name: &str) -> Result<Vec<RuleSpec>, KibanError> {
    let lua = Lua::new();
    let state = Rc::new(RefCell::new(PlanBuilder::default()));
    display_name.clone_into(&mut state.borrow_mut().current_source);

    strip_impure_globals(&lua)?;
    bind_phase1_builders(&lua, &state, CaptureMode::PlanOnly)?;
    bind_policy_builders(&lua, &state)?;
    bind_task_queue(&lua, &state, CaptureMode::PlanOnly)?;

    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(LuaError::external(KibanError::operation(
                "Phase 1 CPU budget exceeded",
                format!("{} ms", PHASE1_CPU_CAP.as_millis()),
            )))
        } else {
            Ok(VmState::Continue)
        }
    });

    let result = lua.load(source).set_name(format!("@{display_name}")).exec();
    lua.remove_interrupt();
    result.map_err(|err| KibanError::luau(Some(PathBuf::from(display_name)), err.to_string()))?;

    let rules = mem::take(&mut state.borrow_mut().plan.rules);
    Ok(rules)
}

pub(crate) fn evaluate_sandbox(
    repo_root: &Path,
    pack_source: &dyn PackSource,
    capture_mode: CaptureMode,
) -> Result<EvaluatedSandbox, KibanError> {
    let start = Instant::now();
    let luaurc = LuauRc::load(repo_root)?;
    let luaurc_digest = luaurc.digest.clone();
    let sources = discover_config_sources(repo_root)?;
    let canonical_root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let default_frame = CallerFrame {
        file: repo_root.to_path_buf(),
        root: repo_root.to_path_buf(),
        canonical_root,
        luaurc,
        display_prefix: None,
    };

    let lua = Lua::new();
    let state = Rc::new(RefCell::new(PlanBuilder::default()));
    let req_state = Rc::new(RefCell::new(RequireState {
        default_frame,
        caller_stack: Vec::new(),
        loading: BTreeSet::new(),
        cached: BTreeMap::new(),
        required_digests: BTreeMap::new(),
    }));

    strip_impure_globals(&lua)?;
    bind_require(&lua, &state, &req_state)?;
    bind_phase1_builders(&lua, &state, capture_mode)?;
    bind_policy_builders(&lua, &state)?;
    bind_task_queue(&lua, &state, capture_mode)?;

    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(LuaError::external(KibanError::operation(
                "Phase 1 CPU budget exceeded",
                format!("{} ms", PHASE1_CPU_CAP.as_millis()),
            )))
        } else {
            Ok(VmState::Continue)
        }
    });

    for src in &sources {
        eval_config_source(&lua, &state, &req_state, src)?;
    }

    let mut pack_digests = BTreeMap::new();
    evaluate_referenced_packs(&lua, &state, &req_state, pack_source, &mut pack_digests)?;

    lua.remove_interrupt();

    let config_digest = compute_config_digest(
        luaurc_digest.as_deref(),
        &sources,
        &req_state.borrow().required_digests,
        &pack_digests,
    );

    let elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    req_state.borrow_mut().cached.clear();
    drop(req_state);
    let evaluated =
        state
            .borrow_mut()
            .build_sandbox(lua, sources, config_digest, elapsed_micros)?;
    drop(state);

    Ok(evaluated)
}

fn evaluate_referenced_packs(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    req_state: &Rc<RefCell<RequireState>>,
    pack_source: &dyn PackSource,
    pack_digests: &mut BTreeMap<String, String>,
) -> Result<(), KibanError> {
    let mut evaluated = BTreeSet::new();
    let mut index = 0usize;
    loop {
        let next_pack = {
            let built = state.borrow();
            built.plan.packs.get(index).cloned()
        };
        let Some(pack) = next_pack else {
            break;
        };
        index += 1;
        if !pack_source.has_pack(&pack) {
            return Err(KibanError::unknown_reference("pack", pack));
        }
        if let Some(ext) = pack_source.external_pack(&pack) {
            if !evaluated.insert(ext.name.clone()) {
                continue;
            }
            eval_external_pack(lua, state, req_state, ext, pack_digests)?;
        }
    }
    Ok(())
}

fn eval_external_pack(
    lua: &Lua,
    state: &Rc<RefCell<PlanBuilder>>,
    req_state: &Rc<RefCell<RequireState>>,
    ext: &ExternalPack,
    pack_digests: &mut BTreeMap<String, String>,
) -> Result<(), KibanError> {
    let canonical_root = ext
        .root
        .canonicalize()
        .map_err(|err| KibanError::io(&ext.root, err))?;
    let canonical_entry = ext
        .entry
        .canonicalize()
        .map_err(|err| KibanError::io(&ext.entry, err))?;
    if !canonical_entry.starts_with(&canonical_root) {
        return Err(KibanError::UnsafeRequire {
            specifier: ext.name.clone(),
            reason: "external pack entrypoint escapes pack root".to_owned(),
        });
    }

    let pack_luaurc = LuauRc::load(&canonical_root)?;
    if let Some(rc_digest) = &pack_luaurc.digest {
        pack_digests.insert(format!("{}/.luaurc", ext.name), rc_digest.clone());
    }

    let source =
        fs::read_to_string(&canonical_entry).map_err(|err| KibanError::io(&ext.entry, err))?;
    let entry_digest = blake3::hash(source.as_bytes()).to_hex().to_string();
    let display_entry = format!("{}/init.luau", ext.name);
    pack_digests.insert(display_entry.clone(), entry_digest);

    let previous_source = {
        let mut builder = state.borrow_mut();
        mem::replace(&mut builder.current_source, display_entry.clone())
    };
    req_state.borrow_mut().caller_stack.push(CallerFrame {
        file: canonical_entry,
        root: canonical_root.clone(),
        canonical_root,
        luaurc: pack_luaurc,
        display_prefix: Some(ext.name.clone()),
    });

    let result = lua
        .load(&source)
        .set_name(format!("@{display_entry}"))
        .exec();

    let _ = req_state.borrow_mut().caller_stack.pop();
    state.borrow_mut().current_source = previous_source;
    result.map_err(|err| KibanError::luau(Some(ext.entry.clone()), err.to_string()))
}

fn compute_config_digest(
    luaurc_digest: Option<&str>,
    sources: &[ConfigSource],
    required_digests: &BTreeMap<String, String>,
    pack_digests: &BTreeMap<String, String>,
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
    for (display_path, digest) in pack_digests {
        hasher.update(b"pack:");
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
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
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
    {
        let mut st = req_state.borrow_mut();
        let mut frame = st.default_frame.clone();
        frame.file.clone_from(&src.path);
        st.caller_stack.push(frame);
    }
    let result = lua
        .load(&src.source)
        .set_name(format!("@{}", src.display_path))
        .exec();
    let _ = req_state.borrow_mut().caller_stack.pop();
    result.map_err(|err| KibanError::luau(Some(src.path.clone()), err.to_string()))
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
            let (target, display_path, next_frame) = {
                let st = req_ref.borrow();
                let frame = st.caller_stack.last().unwrap_or(&st.default_frame);
                let resolved = frame
                    .luaurc
                    .resolve_require(&frame.root, &frame.file, &specifier)
                    .map_err(|err| LuaError::RuntimeError(err.to_string()))?;
                let rel = resolved
                    .strip_prefix(&frame.canonical_root)
                    .unwrap_or(&resolved)
                    .to_string_lossy()
                    .replace('\\', "/");
                let display = match &frame.display_prefix {
                    Some(prefix) => format!("{prefix}/{rel}"),
                    None => rel,
                };
                let mut child = frame.clone();
                child.file.clone_from(&resolved);
                (resolved, display, child)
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
                    return Err(LuaError::external(KibanError::UnsafeRequire {
                        specifier: display_path,
                        reason: "circular require detected".to_owned(),
                    }));
                }
                st.caller_stack.push(next_frame);
            }

            let source = fs::read_to_string(&target).map_err(|err| {
                let mut st = req_ref.borrow_mut();
                let _ = st.caller_stack.pop();
                st.loading.remove(&target);
                LuaError::external(KibanError::io(display_path.as_str(), err))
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
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    lua.globals()
        .set("require", require_fn)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}
