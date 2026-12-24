//! Runs Phase 1 Luau files in a pure sandbox to build a [`Plan`].

pub(crate) mod builders;
mod policy_builders;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use std::{fs, mem};

use blake3::Hasher;
use kiban_core::error::KibanError;
use kiban_core::pack::{ExternalPack, PackSource, STRICT_PACKS};
use kiban_core::plan::{
    AuditLevel, CheckSpec, ComponentSpec, DisableConfig, IgnoreConfig, IgnoreEntry, OverlaySpec,
    Plan, ProfileSpec, RepoSettings, RuleSpec, SanityConfig, SizeBudgetOverride,
    SuppressionsConfig, ToolAdapterSpec,
};
use mlua::{Error as LuaError, Lua, RegistryKey, Value, VmState};

use self::builders::bind_phase1_builders;
use self::policy_builders::bind_policy_builders;
use crate::loader::{ConfigSource, discover_config_sources};
use crate::luaurc::LuauRc;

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
    fn build_plan(
        &mut self,
        sources: Vec<ConfigSource>,
        config_digest: String,
        elapsed_micros: u64,
    ) -> (Plan, BTreeMap<String, CheckCallbacks>) {
        let is_strict = self.repo.strict
            || self
                .packs
                .iter()
                .any(|pack| STRICT_PACKS.contains(&pack.as_str()));
        let default_audit = if is_strict { AuditLevel::Error } else { AuditLevel::Warn };
        let ignore = IgnoreConfig {
            entries: self.ignore_entries.clone(),
            on_unused_ignore: self.audit.unused_ignore.unwrap_or(default_audit),
            on_missing_reason: self.audit.missing_ignore_reason.unwrap_or(default_audit),
        };
        let disable_config = DisableConfig {
            on_unused_disable: self.audit.unused_disable.unwrap_or(default_audit),
            on_missing_reason: self.audit.missing_disable_reason.unwrap_or(default_audit),
            ..self.disable_config.clone()
        };
        let plan = Plan {
            sources: sources.into_iter().map(|s| s.display_path).collect(),
            config_digest,
            elapsed_micros,
            repo: self.repo.clone(),
            size_budget: self.size_budget.clone(),
            ignore,
            disable_config,
            sanity: self.sanity,
            suppressions: self.suppressions.clone(),
            packs: self.packs.clone(),
            disabled: self.disabled.clone(),
            overrides: self.overrides.clone(),
            rules: self.rules.clone(),
            checks: self.checks.clone(),
            tools: self.tools.clone(),
            components: self.components.clone(),
            profiles: self.profiles.clone(),
            overlays: self.overlays.clone(),
        };
        let callbacks = mem::take(&mut self.check_callbacks);
        (plan, callbacks)
    }
}

#[derive(Default)]
pub(super) struct PlanBuilder {
    pub(super) repo: RepoSettings,
    pub(super) size_budget: Option<SizeBudgetOverride>,
    pub(super) ignore_entries: Vec<IgnoreEntry>,
    pub(super) disable_config: DisableConfig,
    pub(super) audit: AuditLevelOverrides,
    pub(super) sanity: SanityConfig,
    pub(super) suppressions: SuppressionsConfig,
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
    pub(super) check_callbacks: BTreeMap<String, CheckCallbacks>,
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

    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(LuaError::RuntimeError(format!(
                "Phase 1 CPU budget exceeded ({} ms)",
                PHASE1_CPU_CAP.as_millis()
            )))
        } else {
            Ok(VmState::Continue)
        }
    });

    let result = lua.load(source).set_name(format!("@{display_name}")).exec();
    lua.remove_interrupt();
    result.map_err(|err| KibanError::luau(Some(PathBuf::from(display_name)), err.to_string()))?;

    let rules = state.borrow().rules.clone();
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

    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let cpu_start = Instant::now();
    lua.set_interrupt(move |_| {
        if cpu_start.elapsed() > PHASE1_CPU_CAP {
            Err(LuaError::RuntimeError(format!(
                "Phase 1 CPU budget exceeded ({} ms)",
                PHASE1_CPU_CAP.as_millis()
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
    let (plan, check_callbacks) =
        state
            .borrow_mut()
            .build_plan(sources, config_digest, elapsed_micros);

    req_state.borrow_mut().cached.clear();
    drop(req_state);
    drop(state);

    Ok(EvaluatedSandbox {
        lua,
        plan,
        check_callbacks,
    })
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
            built.packs.get(index).cloned()
        };
        let Some(pack) = next_pack else {
            break;
        };
        index += 1;
        if !pack_source.has_pack(&pack) {
            return Err(KibanError::Plan(format!(
                "unknown pack {pack:?}; built-in packs start with '@std/' or a known stack name, and external packs load from .kiban/packs, .pm/kiban, $KIBAN_PACKS_DIR, or share/kiban"
            )));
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
                    return Err(LuaError::RuntimeError(format!(
                        "circular require detected: {display_path}"
                    )));
                }
                st.caller_stack.push(next_frame);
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
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    lua.globals()
        .set("require", require_fn)
        .map_err(|err| KibanError::luau(None, err.to_string()))
}
